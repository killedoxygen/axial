package axial;

import java.security.*;
import java.util.*;
import java.util.function.Function;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import org.objectweb.asm.tree.analysis.AnalyzerException;

import static org.objectweb.asm.Opcodes.*;

/**
 * Lambda classes, written ahead of time. The platform otherwise spins one when a call site first runs, on the
 * thread that runs it. These make the same conversions, and a site without captures keeps its single instance.
 * A site that needs anything else stays as it is.
 */
final class Lambdas {
    record Summary(int calls, int classes, String sha256) {}

    private static final String FACTORY = "java/lang/invoke/LambdaMetafactory";
    /** An initializer runs once, so its sites share classes. The JVM can still inline a body of this size. */
    private static final int GROUP = 16;
    private static final int LIMIT = 24 << 20;

    /** Edited callers and generated classes under their final names. */
    final Map<String, byte[]> classes = new TreeMap<>();
    /** The order in which the client starts its classes. Generated ones follow the class that uses them. */
    final List<String> order = new ArrayList<>();
    private final Program program;
    private final Map<String, Map<String, Integer>> members = new HashMap<>();
    private final Map<String, String> hosts = new HashMap<>();
    private int calls, generated, size;

    Lambdas(Inputs inputs, Map<String, byte[]> edited) {
        program = new Program(inputs);
        if (!edited.containsKey(Startup.MAIN)) return;
        write(ClassOrder.from(inputs, Startup.MAIN, Startup.ENTRY), name -> edited.getOrDefault(name, inputs.definition(name).bytes()), LIMIT);
    }

    /** Every lambda of a linked game. The final definitions already include every edit. */
    Lambdas(Inputs linked) {
        program = new Program(linked);
        write(linked.types(), name -> linked.definition(name).bytes(), Integer.MAX_VALUE);
    }

    private void write(Collection<String> names, Function<String, byte[]> source, int limit) {
        var nests = new TreeMap<String, List<String>>();
        for (String name : names) {
            order.add(name);
            if (!program.game(name) || size > limit) continue;
            byte[] bytes = source.apply(name);
            if (!uses(bytes)) continue;
            var type = new ClassNode();
            new ClassReader(bytes).accept(type, 0);
            if (type.nestHostClass != null && !program.game(type.nestHostClass)) continue;
            var groups = groups(type);
            for (var group : groups) {
                classes.put(group.type.name, group.bytes);
                order.add(group.type.name);
                if (nested(type)) nests.computeIfAbsent(group.type.nestHostClass, n -> new ArrayList<>()).add(group.type.name);
            }
            if (groups.isEmpty()) continue;
            var writer = new ClassWriter(0);
            type.accept(writer);
            classes.put(name, writer.toByteArray());
        }
        nests.forEach((host, added) -> {
            var reader = new ClassReader(classes.getOrDefault(host, source.apply(host)));
            var writer = new ClassWriter(reader, 0);
            reader.accept(writer, 0);
            added.forEach(writer::visitNestMember);
            classes.put(host, writer.toByteArray());
        });
    }

    private static boolean uses(byte[] bytes) {
        var reader = new ClassReader(bytes);
        var buffer = new char[reader.getMaxStringLength()];
        for (int i = 1; i < reader.getItemCount(); i++) {
            int offset = reader.getItem(i);
            if (offset != 0 && reader.readByte(offset - 1) == 7 && FACTORY.equals(reader.readUTF8(offset, buffer))) return true;
        }
        return false;
    }

    Summary summary() {
        try {
            var digest = MessageDigest.getInstance("SHA-256");
            for (byte[] bytes : classes.values()) digest.update(bytes);
            return new Summary(calls, generated, HexFormat.of().formatHex(digest.digest()));
        } catch (NoSuchAlgorithmException impossible) {
            throw new AssertionError(impossible);
        }
    }

    /** Forget every lambda. The class order still stands. */
    void clear() {
        order.removeIf(name -> !program.contains(name));
        classes.clear();
        calls = generated = 0;
    }

    /** One generated class. Several bodies select themselves by the number of their instance. */
    private static final class Group {
        final ClassNode type = new ClassNode();
        final List<InsnList> bodies = new ArrayList<>();
        final List<Call> calls = new ArrayList<>();
        byte[] bytes;
    }

    private record Call(MethodNode method, InvokeDynamicInsnNode site, AbstractInsnNode replacement) {}

    // Private members open up to a nest. Older classes have none, so there a private static body loses the modifier.
    private static boolean nested(ClassNode type) { return (type.version & 0xffff) >= V11; }

    private List<Group> groups(ClassNode type) {
        var groups = new ArrayList<Group>();
        var shared = new HashMap<String, Group>();
        String host = type.nestHostClass != null ? type.nestHostClass : type.name;
        for (var method : type.methods) for (var node : method.instructions) {
            if (!(node instanceof InvokeDynamicInsnNode site) || !site.bsm.getOwner().equals(FACTORY) || !site.bsm.getName().equals("metafactory")
                    || !callable(type, host, (Handle) site.bsmArgs[1])) continue;
            boolean single = Type.getArgumentCount(site.desc) == 0;
            String key = single && method.name.equals("<clinit>") ? site.desc + site.name + site.bsmArgs[0] : null;
            var group = shared.get(key);
            if (group == null || group.bodies.size() == GROUP) group = open(type, host, groups.size(), site);
            var body = body(group.type.name, site);
            if (body == null) continue;
            if (group.bodies.isEmpty()) {
                groups.add(group);
                if (key != null) shared.put(key, group);
            }
            group.calls.add(new Call(method, site, single
                ? new FieldInsnNode(GETSTATIC, group.type.name, "i" + group.bodies.size(), Type.getReturnType(site.desc).getDescriptor())
                : new MethodInsnNode(INVOKESTATIC, group.type.name, "create", site.desc, false)));
            group.bodies.add(body);
        }
        groups.removeIf(group -> !finish(group));
        var opened = new HashSet<String>();
        for (var group : groups) for (var call : group.calls) {
            call.method.instructions.set(call.site, call.replacement);
            var body = (Handle) call.site.bsmArgs[1];
            if (!nested(type) && body.getOwner().equals(type.name)) opened.add(body.getName() + body.getDesc());
            calls++;
        }
        for (var method : type.methods) if (opened.contains(method.name + method.desc)) method.access &= ~ACC_PRIVATE;
        return groups;
    }

    /** Whether a class beside the caller may make the same call. */
    private boolean callable(ClassNode caller, String host, Handle body) {
        var member = find(body.getOwner(), body.getName() + body.getDesc());
        if (member == null) return false;
        if ((member.access & ACC_PRIVATE) != 0) return nested(caller) ? nestmate(member.owner, host)
            : member.owner.equals(caller.name) && body.getTag() == H_INVOKESTATIC && (caller.access & ACC_INTERFACE) == 0;
        return body.getTag() != H_INVOKESPECIAL && ((member.access & ACC_PUBLIC) != 0 || beside(member.owner, caller.name))
            && (beside(body.getOwner(), caller.name) || (program.type(body.getOwner()).access() & ACC_PUBLIC) != 0);
    }

    private record Member(String owner, int access) {}

    private Member find(String type, String key) {
        if (type == null || type.startsWith("[") || !program.known(type)) return null;
        var access = members.computeIfAbsent(type, name -> {
            var found = new HashMap<String, Integer>();
            for (var method : program.members(name)) found.put(method.name + method.desc, method.access);
            return found;
        }).get(key);
        if (access != null) return new Member(type, access);
        if (key.startsWith("<")) return null;
        var found = find(program.type(type).parent(), key);
        for (String api : program.type(type).interfaces()) if (found == null) found = find(api, key);
        return found;
    }

    private boolean nestmate(String type, String host) {
        if (!program.game(type)) return false;
        return host.equals(hosts.computeIfAbsent(type, name -> {
            var own = new String[]{name};
            new ClassReader(program.bytes(name)).accept(new ClassVisitor(ASM9) {
                @Override public void visitNestHost(String declared) { own[0] = declared; }
            }, ClassReader.SKIP_CODE | ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
            return own[0];
        }));
    }

    private static boolean beside(String a, String b) {
        return a.substring(0, a.lastIndexOf('/') + 1).equals(b.substring(0, b.lastIndexOf('/') + 1));
    }

    private static Group open(ClassNode caller, String host, int number, InvokeDynamicInsnNode site) {
        var group = new Group();
        group.type.version = caller.version;
        group.type.access = ACC_FINAL | ACC_SUPER | ACC_SYNTHETIC;
        group.type.name = caller.name + "$axial$" + number;
        group.type.superName = "java/lang/Object";
        group.type.interfaces = List.of(Type.getReturnType(site.desc).getInternalName());
        if (nested(caller)) group.type.nestHostClass = host;
        group.type.methods.add(new MethodNode(ACC_PUBLIC, site.name, ((Type) site.bsmArgs[0]).getDescriptor(), null, null));
        var captured = Type.getArgumentTypes(site.desc);
        for (int i = 0; i < captured.length; i++)
            group.type.fields.add(new FieldNode(ACC_PRIVATE | ACC_FINAL, "c" + i, captured[i].getDescriptor(), null, null));
        return group;
    }

    /** What the platform generates for one site: load the captures and convert each argument and the result. */
    private static InsnList body(String self, InvokeDynamicInsnNode site) {
        Type erased = (Type) site.bsmArgs[0], actual = (Type) site.bsmArgs[2];
        var target = (Handle) site.bsmArgs[1];
        boolean creates = target.getTag() == H_NEWINVOKESPECIAL;
        var code = new InsnList();
        if (creates) {
            code.add(new TypeInsnNode(NEW, target.getOwner()));
            code.add(new InsnNode(DUP));
        }
        var expected = new ArrayList<Type>();
        if (!creates && target.getTag() != H_INVOKESTATIC) expected.add(Type.getObjectType(target.getOwner()));
        expected.addAll(List.of(Type.getArgumentTypes(target.getDesc())));
        Type[] captured = Type.getArgumentTypes(site.desc), given = erased.getArgumentTypes(), declared = actual.getArgumentTypes();
        if (expected.size() != captured.length + given.length) return null;
        for (int i = 0; i < captured.length; i++) {
            if (!captured[i].equals(expected.get(i)) && !(reference(captured[i]) && reference(expected.get(i)))) return null;
            code.add(new VarInsnNode(ALOAD, 0));
            code.add(new FieldInsnNode(GETFIELD, self, "c" + i, captured[i].getDescriptor()));
        }
        int slot = 1;
        for (int i = 0; i < given.length; i++) {
            code.add(new VarInsnNode(given[i].getOpcode(ILOAD), slot));
            slot += given[i].getSize();
            if (!convert(code, given[i], declared[i]) || !convert(code, declared[i], expected.get(captured.length + i))) return null;
        }
        int call = switch (target.getTag()) {
            case H_INVOKESTATIC -> INVOKESTATIC;
            case H_NEWINVOKESPECIAL -> INVOKESPECIAL;
            default -> target.isInterface() ? INVOKEINTERFACE : INVOKEVIRTUAL;
        };
        code.add(new MethodInsnNode(call, target.getOwner(), target.getName(), target.getDesc(), target.isInterface()));
        var result = creates ? Type.getObjectType(target.getOwner()) : Type.getReturnType(target.getDesc());
        if (!convert(code, result, erased.getReturnType())) return null;
        code.add(new InsnNode(erased.getReturnType().getOpcode(IRETURN)));
        return code;
    }

    private static boolean reference(Type type) { return type.getSort() >= Type.ARRAY; }

    /** Cast, box, unbox or drop a value. Compilers never emit the wider conversions that the platform also allows. */
    private static boolean convert(InsnList code, Type from, Type to) {
        if (from.equals(to)) return true;
        if (to.getSort() == Type.VOID) {
            code.add(new InsnNode(from.getSize() == 2 ? POP2 : POP));
            return true;
        }
        if (from.getSort() == Type.VOID) return false;
        if (reference(from) && reference(to)) {
            if (!to.getInternalName().equals("java/lang/Object")) code.add(new TypeInsnNode(CHECKCAST, to.getInternalName()));
            return true;
        }
        if (reference(from) == reference(to)) return false;
        var primitive = reference(from) ? to : from;
        String box = box(primitive), other = (reference(from) ? from : to).getInternalName();
        if (reference(from)) {
            if (!other.equals(box)) return false;
            code.add(new MethodInsnNode(INVOKEVIRTUAL, box, primitive.getClassName() + "Value", "()" + primitive, false));
            return true;
        }
        code.add(new MethodInsnNode(INVOKESTATIC, box, "valueOf", "(" + primitive + ")L" + box + ";", false));
        return other.equals(box) || other.equals("java/lang/Object");
    }

    private static String box(Type primitive) {
        return "java/lang/" + switch (primitive.getSort()) {
            case Type.BOOLEAN -> "Boolean";
            case Type.CHAR -> "Character";
            case Type.BYTE -> "Byte";
            case Type.SHORT -> "Short";
            case Type.INT -> "Integer";
            case Type.FLOAT -> "Float";
            case Type.LONG -> "Long";
            default -> "Double";
        };
    }

    /** Add the constructor and either the instances or their factory. A class that does not verify is dropped. */
    private boolean finish(Group group) {
        var type = group.type;
        var site = group.calls.get(0).site;
        var method = type.methods.get(0);
        boolean single = type.fields.isEmpty(), many = group.bodies.size() > 1;
        if (many) type.fields.add(new FieldNode(ACC_PRIVATE | ACC_FINAL, "id", "I", null, null));
        select(type, method, group.bodies);
        var parameters = many ? new Type[]{Type.INT_TYPE} : Type.getArgumentTypes(site.desc);
        var create = new MethodNode(ACC_PRIVATE, "<init>", Type.getMethodDescriptor(Type.VOID_TYPE, parameters), null, null);
        create.visitVarInsn(ALOAD, 0);
        create.visitMethodInsn(INVOKESPECIAL, "java/lang/Object", "<init>", "()V", false);
        int slot = 1;
        for (int i = 0; i < parameters.length; i++) {
            create.visitVarInsn(ALOAD, 0);
            create.visitVarInsn(parameters[i].getOpcode(ILOAD), slot);
            create.visitFieldInsn(PUTFIELD, type.name, type.fields.get(i).name, parameters[i].getDescriptor());
            slot += parameters[i].getSize();
        }
        create.visitInsn(RETURN);
        type.methods.add(create);
        var start = single ? new MethodNode(ACC_STATIC, "<clinit>", "()V", null, null) : new MethodNode(ACC_STATIC, "create", site.desc, null, null);
        for (int i = 0; i < (single ? group.bodies.size() : 1); i++) {
            start.visitTypeInsn(NEW, type.name);
            start.visitInsn(DUP);
            if (many) start.visitIntInsn(BIPUSH, i);
            slot = 0;
            if (!single) for (var parameter : parameters) {
                start.visitVarInsn(parameter.getOpcode(ILOAD), slot);
                slot += parameter.getSize();
            }
            start.visitMethodInsn(INVOKESPECIAL, type.name, "<init>", create.desc, false);
            if (!single) break;
            String api = Type.getReturnType(site.desc).getDescriptor();
            type.fields.add(new FieldNode(ACC_STATIC | ACC_FINAL, "i" + i, api, null, null));
            start.visitFieldInsn(PUTSTATIC, type.name, "i" + i, api);
        }
        start.visitInsn(single ? RETURN : ARETURN);
        type.methods.add(start);
        var writer = new ClassWriter(ClassWriter.COMPUTE_FRAMES) {
            @Override protected String getCommonSuperClass(String a, String b) { return "java/lang/Object"; }
        };
        type.accept(writer);
        group.bytes = writer.toByteArray();
        try {
            if (!Emitter.verify(program, group.bytes, name -> true).isEmpty()) return false;
        } catch (AnalyzerException | RuntimeException unproven) {
            return false;
        }
        generated++;
        size += group.bytes.length;
        return true;
    }

    private static void select(ClassNode type, MethodNode method, List<InsnList> bodies) {
        if (bodies.size() == 1) {
            method.instructions.add(bodies.get(0));
            return;
        }
        var labels = new LabelNode[bodies.size()];
        Arrays.setAll(labels, i -> new LabelNode());
        method.visitVarInsn(ALOAD, 0);
        method.visitFieldInsn(GETFIELD, type.name, "id", "I");
        // The last body is also the default, because every instance has a valid number.
        method.instructions.add(new TableSwitchInsnNode(0, labels.length - 2, labels[labels.length - 1], Arrays.copyOf(labels, labels.length - 1)));
        for (int i = 0; i < labels.length; i++) {
            method.instructions.add(labels[i]);
            method.instructions.add(bodies.get(i));
        }
    }
}
