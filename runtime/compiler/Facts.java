package axial;

import java.util.*;
import java.util.function.Predicate;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Contracts.*;

/** Constant pools locate candidate game classes. Only candidates are decoded into instructions. */
final class Facts {
    private final Program program;
    private final NavigableMap<String, List<String>> users = new TreeMap<>(), strings = new TreeMap<>();
    private final NavigableMap<String, List<Symbol>> members = new TreeMap<>();
    private final Map<String, List<String>> implementors = new HashMap<>();
    private final Inputs inputs;
    private Map<String, List<String>> subclasses;

    Facts(Program program, Inputs inputs) {
        this.program = program;
        this.inputs = inputs;
        for (String name : inputs.types()) {
            var definition = inputs.definition(name);
            if (definition.game()) index(name, new ClassReader(definition.bytes()));
        }
    }

    private void index(String name, ClassReader reader) {
        var buffer = new char[reader.getMaxStringLength()];
        for (int i = 1; i < reader.getItemCount(); i++) {
            int at = reader.getItem(i);
            if (at == 0) continue;
            int tag = reader.readByte(at - 1);
            switch (tag) {
                case 8 -> add(strings, reader.readUTF8(at, buffer), name);
                case 9, 10, 11 -> {
                    int type = reader.getItem(reader.readUnsignedShort(at + 2));
                    add(users, key(reader.readClass(at, buffer), reader.readUTF8(type, buffer),
                        reader.readUTF8(type + 2, buffer)), name);
                }
            }
        }
        for (String api : reader.getInterfaces()) add(implementors, api, name);
        reader.accept(new ClassVisitor(Opcodes.ASM9) {
            @Override public FieldVisitor visitField(int access, String field, String desc, String signature, Object value) {
                add(members, desc, new Symbol(name, field, desc));
                return null;
            }
            @Override public MethodVisitor visitMethod(int access, String method, String desc, String signature, String[] thrown) {
                add(members, desc, new Symbol(name, method, desc));
                return null;
            }
        }, ClassReader.SKIP_CODE | ClassReader.SKIP_DEBUG);
    }

    /** Every class that a constant pool names. */
    static List<String> named(ClassReader reader) {
        var names = new ArrayList<String>();
        var buffer = new char[reader.getMaxStringLength()];
        for (int i = 1; i < reader.getItemCount(); i++) {
            int at = reader.getItem(i);
            if (at != 0 && reader.readByte(at - 1) == 7) names.add(reader.readUTF8(at, buffer));
        }
        return names;
    }

    private static String key(String owner, String name, String desc) { return owner + "." + name + desc; }

    private static <K, V> void add(Map<K, List<V>> index, K key, V value) {
        index.computeIfAbsent(key, k -> new ArrayList<>(2)).add(value);
    }

    /** Classes that hold a string constant with this prefix. */
    Set<String> literal(String value) { return union(strings, value); }

    /** Members declared with this descriptor prefix. A field descriptor is always complete. */
    Set<Symbol> declared(String desc) { return union(members, desc); }

    /** Members whose whole descriptor has this shape. */
    List<Symbol> shaped(String pattern) {
        var shape = java.util.regex.Pattern.compile(pattern).asMatchPredicate();
        return members.entrySet().stream().filter(entry -> shape.test(entry.getKey())).flatMap(entry -> entry.getValue().stream()).toList();
    }

    List<String> implementors(String api) { return implementors.getOrDefault(api, List.of()); }

    /** Direct subclasses, including those that a loader adds. */
    List<String> subclasses(String parent) {
        if (subclasses == null) {
            subclasses = new HashMap<>();
            for (String name : inputs.types()) add(subclasses, program.type(name).parent(), name);
        }
        return subclasses.getOrDefault(parent, List.of());
    }

    /** Classes that refer to any overload of a method. */
    Set<String> users(String owner, String name) { return union(users, key(owner, name, "(")); }

    /** Classes that refer to any member of these classes. */
    Set<String> users(String owners) { return union(users, owners); }

    private static <V> Set<V> union(NavigableMap<String, List<V>> index, String prefix) {
        var found = new LinkedHashSet<V>();
        for (var entry : index.tailMap(prefix, true).entrySet()) {
            if (!entry.getKey().startsWith(prefix)) break;
            found.addAll(entry.getValue());
        }
        return found;
    }

    /** Every direct call of one exact member, in declaration and instruction order. */
    List<Program.Point> calls(String owner, String name, String desc) {
        var found = new ArrayList<Program.Point>();
        for (String user : users.getOrDefault(key(owner, name, desc), List.of()))
            for (var method : program.code(user).methods)
                for (var node : method.instructions)
                    if (is(node, owner, name, desc)) found.add(new Program.Point(user, method, node));
        return found;
    }

    static boolean mentions(MethodNode method, String text) {
        for (var node : method.instructions) if (node instanceof LdcInsnNode constant && text.equals(constant.cst)) return true;
        return false;
    }

    static boolean is(AbstractInsnNode node, String owner, String name, String desc) {
        return node instanceof MethodInsnNode call && call.owner.equals(owner) && call.name.equals(name)
            && call.desc.equals(desc);
    }

    static <T> T unique(Iterable<T> values, Predicate<T> matches, String role) {
        T result = null;
        for (T value : values) {
            if (!matches.test(value)) continue;
            if (result != null) throw new Refused(Reason.AMBIGUOUS, role);
            result = value;
        }
        if (result == null) throw new Refused(Reason.MISSING, role);
        return result;
    }
}
