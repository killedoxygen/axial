package axial;

import java.io.*;
import java.util.*;
import java.util.function.Function;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Contracts.*;
import static org.objectweb.asm.Opcodes.*;

/** Every definition visible to the game, read without defining any of them. */
final class Program {
    /** One instruction in the pristine program. */
    record Point(String owner, MethodNode method, AbstractInsnNode at) {
        @Override public String toString() { return owner + "." + method.name + method.desc; }
    }

    record Type(String parent, List<String> interfaces, int access) {
        boolean isInterface() { return (access & ACC_INTERFACE) != 0; }
    }

    private static final String OBJECT = "java/lang/Object";
    private final Inputs inputs;
    private final Map<String, Type> types = new HashMap<>();
    private final Map<String, ClassNode> code = new HashMap<>();
    private final Map<MethodNode, Flow> flows = new IdentityHashMap<>();
    private final Map<Class<?>, Object> roles = new HashMap<>();
    private Facts facts;

    Program(Inputs inputs) { this.inputs = inputs; }

    Facts facts() {
        if (facts == null) facts = new Facts(this, inputs);
        return facts;
    }

    /** Pristine instructions with their line numbers. Callers never mutate this tree. */
    ClassNode code(String name) {
        return code.computeIfAbsent(name, key -> {
            var definition = inputs.definition(key);
            if (definition == null) throw new Refused(Reason.MISSING_CLASS, key);
            var node = new ClassNode();
            new ClassReader(definition.bytes()).accept(node, ClassReader.SKIP_FRAMES);
            return node;
        });
    }

    /** One structural answer serves every pass that asks for it. */
    <T> T role(Class<T> type, Function<Program, T> match) {
        var known = roles.get(type);
        if (known == null) roles.put(type, known = match.apply(this));
        return type.cast(known);
    }

    byte[] bytes(String name) { return inputs.definition(name).bytes(); }

    /** The archive that defines a class, or null when nothing does. */
    String archive(String name) {
        var definition = inputs.definition(name);
        return definition == null ? null : definition.archive();
    }

    /** Every class from the archive that defines this one. */
    Set<String> peers(String name) {
        var found = new TreeSet<String>();
        for (String type : inputs.types()) if (archive(type).equals(archive(name))) found.add(type);
        return found;
    }

    MethodNode method(Names.Symbol symbol) {
        for (var method : code(symbol.owner()).methods)
            if (method.name.equals(symbol.name()) && method.desc.equals(symbol.descriptor())) return method;
        throw new Refused(Reason.MISSING_MEMBER, symbol.owner() + "." + symbol.name());
    }

    /** Whether a class carries its own code for a method. */
    boolean declares(String type, String name, String desc) {
        return code(type).methods.stream().anyMatch(m -> m.name.equals(name) && m.desc.equals(desc) && (m.access & ACC_ABSTRACT) == 0);
    }

    /** The only member that a class declares with this descriptor. */
    Names.Symbol only(String owner, String desc) {
        var type = code(owner);
        var names = new ArrayList<String>();
        for (var m : type.methods) if (m.desc.equals(desc) && (m.access & ACC_SYNTHETIC) == 0) names.add(m.name);
        for (var f : type.fields) if (f.desc.equals(desc) && (f.access & ACC_SYNTHETIC) == 0) names.add(f.name);
        return new Names.Symbol(owner, Facts.unique(names, n -> true, owner + desc), desc);
    }

    Flow flow(String owner, MethodNode method) {
        return flows.computeIfAbsent(method, body -> new Flow(owner, body));
    }

    Flow flow(Point point) { return flow(point.owner, point.method); }

    /** Whether code in one class may name a type or member. Private members need nestmates that agree on both ends. */
    void accessible(String from, String type, int access, String name) {
        if (type.equals(from) || (access & ACC_PUBLIC) != 0) return;
        if (packageOf(type).equals(packageOf(from))) {
            if ((access & ACC_PRIVATE) == 0) return;
            var source = code(type);
            var caller = code(from);
            if (from.equals(source.nestHostClass) && caller.nestMembers != null && caller.nestMembers.contains(type)) return;
        }
        throw new Refused(Reason.ACCESS, type + "." + name);
    }

    private static String packageOf(String type) { return type.substring(0, type.lastIndexOf('/') + 1); }

    boolean contains(String name) { return inputs.definition(name) != null; }

    /** Whether the program, the helpers or the platform declare a type. */
    boolean known(String name) {
        try {
            type(name);
            return true;
        } catch (Refused missing) {
            return false;
        }
    }

    /** Declared methods without their code. */
    List<MethodNode> members(String name) {
        var definition = inputs.definition(name);
        try (var source = definition != null ? new ByteArrayInputStream(definition.bytes()) : platform(name)) {
            if (source == null) throw new Refused(Reason.MISSING_CLASS, name);
            var node = new ClassNode();
            new ClassReader(source).accept(node, ClassReader.SKIP_CODE);
            return node.methods;
        } catch (IOException failure) {
            throw new UncheckedIOException(failure);
        }
    }

    boolean game(String name) {
        var definition = inputs.definition(name);
        return definition != null && definition.game();
    }

    Type type(String name) {
        Type known = types.get(name);
        if (known != null) return known;
        var definition = inputs.definition(name);
        try (var source = definition != null ? new ByteArrayInputStream(definition.bytes()) : platform(name)) {
            if (source == null) throw new Refused(Reason.MISSING_CLASS, name);
            var reader = new ClassReader(source);
            known = new Type(reader.getSuperName(), List.of(reader.getInterfaces()), reader.getAccess());
        } catch (IOException failure) {
            throw new UncheckedIOException(failure);
        }
        types.put(name, known);
        return known;
    }

    // The compiler's own platform supplies JDK hierarchies as bytes. Helpers come
    // from this bundle. Any other name is unknown and refuses the edit.
    private static InputStream platform(String name) {
        return name.startsWith("axial/runtime/") ? Program.class.getResourceAsStream("/" + name + ".class")
            : ClassLoader.getPlatformClassLoader().getResourceAsStream(name + ".class");
    }

    /** The verifier treats every interface as Object. */
    boolean assignable(String target, String source) {
        if (target.equals(source) || target.equals(OBJECT) || type(target).isInterface()) return true;
        for (String next = source; next != null; next = type(next).parent)
            if (next.equals(target)) return true;
        return false;
    }

    String common(String a, String b) {
        if (a.equals(b)) return a;
        if (type(a).isInterface() || type(b).isInterface()) return OBJECT;
        while (!assignable(a, b)) a = type(a).parent;
        return a;
    }
}
