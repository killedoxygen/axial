package axial;

import cpw.mods.modlauncher.serviceapi.ILaunchPluginService;
import java.io.*;
import java.util.*;
import java.util.function.Consumer;
import java.util.logging.Logger;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/** Code of mods that sees each class, as mods have it. */
final class TestHooks {
    private static final List<String> names = new ArrayList<>();

    /** Finds methods, changes them with what it had before, and logs that. */
    static final class Changes {
        private static final Logger log = Logger.getLogger("changes");
        private static final Map<String, String> known = Map.of("a", "b");
        private final Set<String> wanted = new HashSet<>(Set.of("run"));

        public void postApply(String name, ClassNode node, String mixin, Object info) {
            var found = new ArrayList<MethodNode>();
            node.methods.forEach(method -> { if (wanted.contains(method.name)) found.add(method); });
            for (var method : found) {
                for (var at : method.instructions.toArray()) if (at instanceof MethodInsnNode call && known.containsKey(call.name)) call.name = known.get(call.name);
                method.instructions.insert(new InsnNode(NOP));
                log.info("changed " + method.name);
            }
            var counts = new int[1];
            node.accept(new ClassVisitor(ASM9) {
                private String last;
                @Override public void visitSource(String source, String debug) { last = source; counts[0]++; }
            });
            node.interfaces.removeIf(known::containsKey);
        }
    }

    /** Notes something before a mixin and needs it after that. */
    static final class Between {
        private String source;
        public void preApply(String name, ClassNode node, String mixin, Object info) { source = node.sourceFile; }
        public void postApply(String name, ClassNode node, String mixin, Object info) { node.sourceFile = source; }
    }

    static final class Read {
        private String last;
        public void preApply(String name, ClassNode node, String mixin, Object info) { last = name; }
        String last() { return last; }
    }

    static final class Static {
        static boolean changed;
        public void preApply(String name, ClassNode node, String mixin, Object info) { changed = true; }
    }

    /** Sets its field anew for each class. */
    static class Resets {
        String wanted;
        public byte[] transform(String name, String transformed, byte[] bytes) {
            wanted = "run";
            return wants(name) ? transform(bytes) : bytes;
        }
        private byte[] transform(byte[] bytes) { return bytes.clone(); }
        boolean wants(String name) { return name.equals(wanted); }
    }

    static class Shows {
        String wanted;
        public byte[] transform(String name, String transformed, byte[] bytes) {
            wanted = name;
            return bytes;
        }
        static String last(Shows shows) { return shows.wanted; }
    }

    static final class Counts {
        private int count;
        public byte[] transform(String name, String transformed, byte[] bytes) {
            count++;
            return bytes;
        }
    }

    /** Keeps the names in another class, through a method that only gets the list. */
    static final class Elsewhere {
        static void put(List<String> into, String name) { into.add(name); }
        public byte[] transform(String name, String transformed, byte[] bytes) {
            put(names, name);
            return bytes;
        }
    }

    static final class Visits {
        static final class Visitor extends ClassVisitor {
            private final List<String> into;
            Visitor(List<String> into) { super(ASM9); this.into = into; }
            @Override public MethodVisitor visitMethod(int access, String name, String desc, String signature, String[] thrown) {
                into.add(name);
                return null;
            }
        }
        public byte[] transform(String name, String transformed, byte[] bytes) {
            new ClassReader(bytes).accept(new Visitor(names), 0);
            return bytes;
        }
    }

    static final class Unknown {
        private final Consumer<ClassNode> next;
        Unknown(Consumer<ClassNode> next) { this.next = next; }
        public void preApply(String name, ClassNode node, String mixin, Object info) { next.accept(node); }
    }

    /** One gets a function that only changes the class, the other one that keeps it. */
    record Holds(Object target, Consumer<ClassNode> next) {
        public ClassNode transform(ClassNode node, Object context) {
            next.accept(node);
            return node;
        }
    }

    record Keeps(Object target, Consumer<ClassNode> next) {
        public ClassNode transform(ClassNode node, Object context) {
            next.accept(node);
            return node;
        }
    }

    interface Step { void run(ClassNode node); }

    static final class Known implements Step { @Override public void run(ClassNode node) { node.sourceFile = null; } }

    /** One class shows what a step does. A lambda can do something else. */
    static final class Steps {
        private final List<Step> steps;
        Steps(List<Step> steps) { this.steps = steps; }
        public void preApply(String name, ClassNode node, String mixin, Object info) { steps.forEach(step -> step.run(node)); }
    }

    static final class Makes {
        static Object holds(String name) { return List.of(new Holds(name, node -> node.sourceFile = name), new Holds(name, node -> node.fields.removeIf(field -> field.name.equals(name)))); }
        static final Step step = node -> names.add(node.name);
        static Object keeps(String name) { return List.of(new Keeps(name, node -> node.sourceFile = name), new Keeps(name, node -> names.add(node.name))); }
    }

    static final class Later {
        public void preApply(String name, ClassNode node, String mixin, Object info) { node.methods.forEach(method -> names.add(method.name)); }
    }

    static final class Nested {
        private static final Map<String, List<String>> all = new HashMap<>(Map.of("a", new ArrayList<>()));
        public void preApply(String name, ClassNode node, String mixin, Object info) { for (var entry : all.entrySet()) entry.getValue().add(name); }
    }

    /** Notes something only in tests of its own. */
    static final class Tests {
        static final boolean ENABLED = System.getProperty("tests") != null;
        private final boolean more = Boolean.getBoolean("more");
        public void preApply(String name, ClassNode node, String mixin, Object info) { if (more || ENABLED) names.add(name); }
    }

    /** Stands before another transformer and lets that one see the loader of the game. */
    static final class Before implements ILaunchPluginService {
        private final ILaunchPluginService next;
        private final ClassLoader game = Thread.currentThread().getContextClassLoader();
        Before(ILaunchPluginService next) { this.next = next; }
        @Override public String name() { return next.name(); }
        @Override public EnumSet<Phase> handlesClass(Type type, boolean empty) { return next.handlesClass(type, empty); }
        @Override public int processClassWithFlags(Phase phase, ClassNode node, Type type, String reason) {
            var thread = Thread.currentThread();
            var old = thread.getContextClassLoader();
            try {
                thread.setContextClassLoader(game);
                return next.processClassWithFlags(phase, node, type, reason);
            } finally {
                thread.setContextClassLoader(old);
            }
        }
    }

    /** Gives the old loader back only sometimes. */
    static final class Forgets {
        private final ClassLoader game = Thread.currentThread().getContextClassLoader();
        public void preApply(String name, ClassNode node, String mixin, Object info) {
            var old = Thread.currentThread().getContextClassLoader();
            Thread.currentThread().setContextClassLoader(game);
            if (node.fields.isEmpty()) return;
            Thread.currentThread().setContextClassLoader(old);
        }
    }

    static void verify() throws IOException {
        var classes = new HashMap<String, byte[]>();
        var children = new HashMap<String, Set<String>>();
        for (String name : List.of("", "$Changes", "$Changes$1", "$Between", "$Read", "$Static", "$Resets", "$Shows", "$Counts", "$Elsewhere", "$Visits", "$Visits$Visitor", "$Unknown", "$Holds", "$Keeps", "$Makes", "$Step", "$Known", "$Steps", "$Later", "$Nested", "$Tests", "$Before", "$Forgets"))
            try (var in = TestHooks.class.getResourceAsStream("TestHooks" + name + ".class")) {
                byte[] bytes = in.readAllBytes();
                classes.put("axial/TestHooks" + name, bytes);
                var reader = new ClassReader(bytes);
                for (String parent : reader.getInterfaces()) children.computeIfAbsent(parent, key -> new HashSet<>()).add("axial/TestHooks" + name);
                children.computeIfAbsent(reader.getSuperName(), key -> new HashSet<>()).add("axial/TestHooks" + name);
            }
        var hooks = new Hooks(classes, children, Set.of("any"));
        for (String name : List.of("tests", "more")) assert !new Hooks(classes, children, Set.of(name)).beyond("axial/TestHooks$Tests").isEmpty() : name;
        for (String name : List.of("Changes", "Between", "Resets", "Holds", "Tests", "Before")) assert hooks.beyond("axial/TestHooks$" + name).isEmpty() : hooks.beyond("axial/TestHooks$" + name);
        for (String name : List.of("Read", "Static", "Shows", "Counts", "Elsewhere", "Visits", "Unknown", "Keeps", "Steps", "Later", "Nested", "Forgets", "Absent"))
            assert !hooks.beyond("axial/TestHooks$" + name).isEmpty() : name;
    }
}
