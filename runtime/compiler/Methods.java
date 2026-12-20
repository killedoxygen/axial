package axial;

import java.io.*;
import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;
import org.objectweb.asm.tree.*;

import static axial.Contracts.*;
import static org.objectweb.asm.Opcodes.*;

/** Bind complete Java methods to a single definition. The template's types never enter the game. */
final class Methods extends Remapper {
    private static final String SCHEMA = "schema/play/";
    private final Contracts contracts;
    private final String owner;
    private final ClassNode target;
    private final Map<String, String> types = new HashMap<>();
    private final Map<String, String> declarations = new HashMap<>();
    private final Remapper logical = new Remapper(ASM9) {
        @Override public String map(String type) {
            if (!type.startsWith(SCHEMA)) return type;
            String resolved = types.get(type.substring(SCHEMA.length()));
            if (resolved == null) throw new Refused(Reason.MISSING_CLASS, type);
            return resolved;
        }
    };

    Methods(Contracts contracts, String owner) {
        super(ASM9);
        this.contracts = contracts;
        this.owner = owner;
        this.target = contracts.replace(owner);
    }

    Methods type(String alias, String logicalName) {
        types.put(alias, logicalName);
        return this;
    }

    Methods types(String directory, String... names) {
        for (String name : names) type(name, directory + name);
        return this;
    }

    Methods declared(String alias, String name, String declaration) {
        declarations.put(SCHEMA + alias + "." + name, declaration);
        return this;
    }

    @Override public String map(String type) {
        if (!type.startsWith(SCHEMA)) return type;
        var reference = contracts.type(logical.map(type));
        accessible(target, reference, reference.access, reference.name);
        return reference.name;
    }

    // A template's package grants no access in the destination. Permit private nestmates only
    // when both ends agree. Cross-package calls require a public contract.
    static void accessible(ClassNode caller, ClassNode source, int access, String name) {
        if (source.name.equals(caller.name) || (access & ACC_PUBLIC) != 0) return;
        int end = source.name.lastIndexOf('/') + 1;
        if (caller.name.lastIndexOf('/') + 1 == end && caller.name.regionMatches(0, source.name, 0, end)) {
            if ((access & ACC_PRIVATE) == 0) return;
            if (caller.name.equals(source.nestHostClass) && caller.nestMembers != null
                    && caller.nestMembers.contains(source.name)) return;
        }
        throw new Refused(Reason.ACCESS, source.name + "." + name);
    }

    private String resolve(String type, String name, String descriptor, int opcode) {
        if (!type.startsWith(SCHEMA)) return name;
        if (name.startsWith("axial$")) {
            if (!logical.map(type).equals(owner)) throw new Refused(Reason.ACCESS, name);
            return name;
        }
        if (name.equals("getClass") && descriptor.equals("()Ljava/lang/Class;")
                && (opcode == INVOKEVIRTUAL || opcode == INVOKEINTERFACE)) return name;
        if (name.equals("endOfData") && descriptor.equals("()Ljava/lang/Object;") && opcode == INVOKEVIRTUAL
                && target.superName.equals("com/google/common/collect/AbstractIterator")) return name;
        boolean method = descriptor.startsWith("(");
        String declaration = declarations.getOrDefault(type + "." + name, logical.map(type));
        String desc = method ? logical.mapMethodDesc(descriptor) : logical.mapDesc(descriptor);
        var key = contracts.names.symbol(declaration, name, desc);
        var source = contracts.type(declaration);
        int visibility = ACC_PUBLIC | ACC_PRIVATE | ACC_PROTECTED;
        int flags = opcode == INVOKESTATIC || opcode == GETSTATIC || opcode == PUTSTATIC ? ACC_STATIC : 0;
        if (method) {
            for (var m : source.methods)
                if (m.name.equals(key.name()) && m.desc.equals(key.descriptor())) {
                    accessible(target, source, m.access, name);
                    return contracts.method(declaration, name, flags | (m.access & (visibility |
                        ACC_ABSTRACT | ACC_NATIVE | ACC_SYNCHRONIZED)), desc).name();
                }
        } else {
            for (var f : source.fields)
                if (f.name.equals(key.name()) && f.desc.equals(key.descriptor())) {
                    accessible(target, source, f.access, name);
                    return contracts.field(declaration, name, flags | (f.access & (visibility |
                        ACC_FINAL | ACC_VOLATILE)), desc).name();
                }
        }
        throw new Refused(Reason.MISSING_MEMBER, declaration + "." + name + desc);
    }

    private MethodNode translate(MethodNode method, String type, String name) {
        int opcode = (method.access & ACC_STATIC) != 0 ? INVOKESTATIC : INVOKEVIRTUAL;
        String linked = resolve(type, name, method.desc, opcode);
        var body = new MethodNode(method.access, linked, mapMethodDesc(method.desc), null, null);
        method.accept(new MethodRemapper(body, this) {
            @Override public void visitMethodInsn(int op, String ref, String member, String desc, boolean itf) {
                if (ref.startsWith(SCHEMA) && ((contracts.type(logical.map(ref)).access & ACC_INTERFACE) != 0) != itf)
                    throw new Refused(Reason.HIERARCHY, ref);
                body.visitMethodInsn(op, mapType(ref), resolve(ref, member, desc, op), mapMethodDesc(desc), itf);
            }

            @Override public void visitFieldInsn(int op, String ref, String member, String desc) {
                body.visitFieldInsn(op, mapType(ref), resolve(ref, member, desc, op), mapDesc(desc));
            }
        });
        return body;
    }

    void bind(String template, String variant) {
        type(template, owner);
        var code = new ClassNode();
        try (var source = Methods.class.getResourceAsStream("/templates/" + SCHEMA + template + ".class")) {
            new ClassReader(source).accept(code, ClassReader.SKIP_DEBUG | ClassReader.EXPAND_FRAMES);
        } catch (IOException failure) {
            throw new UncheckedIOException(failure);
        }
        for (var method : code.methods) {
            if (method.name.startsWith("<") || (method.access & (ACC_ABSTRACT | ACC_NATIVE)) != 0) continue;
            String name = method.name;
            int prefix = name.indexOf('$');
            if (prefix >= 0 && !name.startsWith("axial$")) {
                if (!name.substring(0, prefix).equals(variant)) continue;
                name = name.substring(prefix + 1);
            }
            var body = translate(method, code.name, name);
            String linked = body.name, desc = body.desc;
            if (linked.startsWith("axial$")) {
                if ((method.access & ACC_PRIVATE) == 0) throw new Refused(Reason.ACCESS, name);
                body.access |= ACC_SYNTHETIC;
                target.methods.add(body);
                continue;
            }
            var original = target.methods.stream().filter(m -> m.name.equals(linked) && m.desc.equals(desc))
                .findFirst().orElseThrow(() -> new Refused(Reason.MISSING_MEMBER, linked));
            if (((original.access ^ body.access) & (ACC_STATIC | ACC_NATIVE | ACC_ABSTRACT | ACC_SYNCHRONIZED)) != 0)
                throw new Refused(Reason.ACCESS, linked);
            String fallback = "axial$original$" + name;
            if (calls(body).stream().anyMatch(m -> m.owner().equals(target.name) && m.name().equals(fallback))) {
                var copy = new MethodNode(ACC_PRIVATE | ACC_SYNTHETIC | (original.access & ACC_STATIC), fallback, desc, null, null);
                original.accept(copy);
                target.methods.add(copy);
            }
            original.localVariables = null;
            original.visibleLocalVariableAnnotations = original.invisibleLocalVariableAnnotations = null;
            original.instructions = body.instructions;
            original.tryCatchBlocks = body.tryCatchBlocks;
            original.maxLocals = body.maxLocals;
            original.maxStack = body.maxStack;
        }
        for (var method : target.methods) {
            for (var call : calls(method)) {
                if (!call.owner().equals(target.name) || !call.name().startsWith("axial$")) continue;
                if (target.methods.stream().noneMatch(m -> (m.name + m.desc).equals(call.key())
                        && ((m.access & ACC_STATIC) != 0) == (call.opcode() == INVOKESTATIC)))
                    throw new Refused(Reason.MISSING_MEMBER, call.key());
            }
        }
    }
}
