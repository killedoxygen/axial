package axial;

import java.io.*;
import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;
import org.objectweb.asm.tree.*;

import static axial.Contracts.*;
import static org.objectweb.asm.Opcodes.*;

/**
 * Java methods compiled against placeholder types. A match binds every placeholder to what it found,
 * so an edit never searches for a name. Placeholders never enter the game.
 */
final class Template extends Remapper {
    private static final String SCHEMA = "schema/";
    private final Program program;
    private final String owner;
    private final List<String> sources;
    private final Map<String, String> types = new HashMap<>();
    private final Map<String, Names.Symbol> members = new TreeMap<>();

    /** Every source class contributes its methods to one owner. */
    Template(Program program, String owner, String... sources) {
        super(ASM9);
        this.program = program;
        this.owner = owner;
        this.sources = List.of(sources);
        for (String source : sources) types.put(source, owner);
    }

    Template type(String alias, String actual) {
        types.put(alias, actual);
        return this;
    }

    /** The owner's members go by their own name. Any other member follows its type and a dot. */
    Template member(String alias, Names.Symbol actual) {
        members.put(alias, actual);
        return this;
    }

    Collection<Names.Symbol> evidence() { return members.values(); }

    @Override public String map(String type) {
        if (!type.startsWith(SCHEMA)) return type;
        String actual = types.get(type.substring(SCHEMA.length()));
        if (actual == null) throw new Refused(Reason.MISSING_CLASS, type);
        if (program.contains(actual)) accessible(actual, program.type(actual).access(), actual);
        return actual;
    }

    @Override public String mapFieldName(String type, String name, String desc) { return resolve(type, name, desc, mapDesc(desc)); }

    @Override public String mapMethodName(String type, String name, String desc) { return resolve(type, name, desc, mapMethodDesc(desc)); }

    /** A constant that repeats a member's alias stands for its name. */
    @Override public Object mapValue(Object value) {
        return value instanceof String alias && members.containsKey(alias) ? members.get(alias).name() : super.mapValue(value);
    }

    private String resolve(String type, String name, String desc, String actual) {
        if (!type.startsWith(SCHEMA)) return name;
        String declared = map(type);
        boolean local = declared.equals(owner);
        if (local && name.startsWith("axial$")) return name;
        if (local && name.startsWith("lambda$")) return "axial$" + name;
        var found = members.get(local ? name : type.substring(SCHEMA.length()) + "." + name);
        if (found == null) {
            // Only a library keeps its names, so only a library member can stand for itself.
            if (local || program.game(declared) || !library(declared, name, actual))
                throw new Refused(Reason.MISSING_MEMBER, type + "." + name + desc);
            return name;
        }
        if (!found.descriptor().equals(actual)) throw new Refused(Reason.DESCRIPTOR, type + "." + name + desc);
        accessible(found.owner(), access(found), name);
        return found.name();
    }

    private boolean library(String type, String name, String desc) {
        for (String next = type; next != null; next = program.type(next).parent()) {
            if (program.members(next).stream().anyMatch(m -> m.name.equals(name) && m.desc.equals(desc))) return true;
            for (String api : program.type(next).interfaces()) if (library(api, name, desc)) return true;
        }
        return false;
    }

    private int access(Names.Symbol symbol) {
        var type = program.code(symbol.owner());
        for (var m : type.methods) if (m.name.equals(symbol.name()) && m.desc.equals(symbol.descriptor())) return m.access;
        for (var f : type.fields) if (f.name.equals(symbol.name()) && f.desc.equals(symbol.descriptor())) return f.access;
        throw new Refused(Reason.MISSING_MEMBER, symbol.owner() + "." + symbol.name());
    }

    // The placeholder package grants no access in the game. Private members need nestmates that agree on both ends.
    private void accessible(String type, int access, String name) {
        if (type.equals(owner) || (access & ACC_PUBLIC) != 0) return;
        if (packageOf(type).equals(packageOf(owner))) {
            if ((access & ACC_PRIVATE) == 0) return;
            var source = program.code(type);
            var caller = program.code(owner);
            if (owner.equals(source.nestHostClass) && caller.nestMembers != null && caller.nestMembers.contains(type)) return;
        }
        throw new Refused(Reason.ACCESS, type + "." + name);
    }

    private static String packageOf(String type) { return type.substring(0, type.lastIndexOf('/') + 1); }

    /** Methods under their final names. A new one is private to the edit. */
    List<MethodNode> methods() {
        var methods = new ArrayList<MethodNode>();
        for (String source : sources) {
            var code = new ClassNode();
            var bound = new ClassNode();
            try (var input = Template.class.getResourceAsStream("/templates/" + SCHEMA + source + ".class")) {
                new ClassReader(input).accept(code, ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
            } catch (IOException failure) {
                throw new UncheckedIOException(failure);
            }
            // Declarations without code are placeholders. So is a constructor without parameters.
            code.methods.removeIf(m -> (m.access & (ACC_ABSTRACT | ACC_NATIVE)) != 0 || (m.name + m.desc).equals("<init>()V"));
            code.accept(new ClassRemapper(bound, this));
            for (var method : bound.methods) {
                method.access = method.access & ACC_STATIC | ACC_PRIVATE | ACC_SYNTHETIC;
                for (var node : method.instructions)
                    if (node instanceof MethodInsnNode call && (call.getOpcode() == INVOKEVIRTUAL || call.getOpcode() == INVOKEINTERFACE)) {
                        call.itf = program.type(call.owner).isInterface();
                        call.setOpcode(call.itf ? INVOKEINTERFACE : INVOKEVIRTUAL);
                    }
                methods.add(method);
            }
        }
        return methods;
    }
}
