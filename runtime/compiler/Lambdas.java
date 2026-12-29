package axial;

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
    private static final String FACTORY = "java/lang/invoke/LambdaMetafactory";
    /** An initializer runs once, so its sites share classes. The JVM can still inline a body of this size. */
    private static final int GROUP = 16;
    private static final int LIMIT = 24 << 20;

    /** Edited callers and generated classes under their final names. */
    final Map<String, byte[]> classes = new TreeMap<>();
    /** The order in which the client starts its classes. Generated ones follow the class that uses them. */
    final List<String> order = new ArrayList<>();
    private final Program program;
    /** Whether mods can be in it. */
    private final boolean linked;
    private final Map<String, Map<String, Integer>> members = new HashMap<>();
    private int size;

    Lambdas(Inputs inputs, Map<String, byte[]> edited) {
        program = new Program(inputs);
        linked = false;
        if (!edited.containsKey(Startup.MAIN)) return;
        write(ClassOrder.from(inputs, Startup.MAIN, Startup.ENTRY), name -> edited.getOrDefault(name, inputs.definition(name).bytes()), LIMIT);
    }

    /** Every lambda of a linked game. The final definitions already include every edit. */
    Lambdas(Inputs linked) {
        program = new Program(linked);
        this.linked = true;
        write(linked.types(), name -> linked.definition(name).bytes(), Integer.MAX_VALUE);
    }

    private void write(Collection<String> names, Function<String, byte[]> source, int limit) {
        for (String name : names) {
            order.add(name);
            if (!program.game(name) || size > limit) continue;
            byte[] bytes = source.apply(name);
            if (!Facts.named(new ClassReader(bytes)).contains(FACTORY)) continue;
            var type = new ClassNode();
            new ClassReader(bytes).accept(type, 0);
            var groups = groups(type);
            for (var group : groups) {
                classes.put(group.type.name, group.bytes);
                order.add(group.type.name);
            }
            if (groups.isEmpty()) continue;
            var writer = new ClassWriter(0);
            type.accept(writer);
            classes.put(name, writer.toByteArray());
        }
    }

    /** Forget every lambda. The class order still stands. */
    void clear() {
        order.removeIf(name -> !program.contains(name));
        classes.clear();
    }

    /** One generated class. Several bodies select themselves by the number of their instance. */
    private static final class Group {
        final ClassNode type = new ClassNode();
        final List<InsnList> bodies = new ArrayList<>();
        final List<Call> calls = new ArrayList<>();
        byte[] bytes;
    }

    private record Call(MethodNode method, InvokeDynamicInsnNode site, AbstractInsnNode replacement) {}

    private List<Group> groups(ClassNode type) {
        var groups = new ArrayList<Group>();
        var shared = new HashMap<String, Group>();
        var uses = uses(type);
        for (var method : type.methods) for (var node : method.instructions) {
            if (!(node instanceof InvokeDynamicInsnNode site) || !site.bsm.getOwner().equals(FACTORY) || !site.bsm.getName().equals("metafactory")) continue;
            var target = target(type, (Handle) site.bsmArgs[1]);
            if (target == null) continue;
            boolean single = Type.getArgumentCount(site.desc) == 0;
            String key = single && method.name.equals("<clinit>") ? shape(type, site) : null;
            var group = shared.get(key);
            if (group == null || group.bodies.size() == GROUP) group = open(type, groups.size(), site);
            var body = body(group.type.name, site, target);
            if (body == null) continue;
            if (group.bodies.isEmpty()) {
                groups.add(group);
                if (key != null) shared.put(key, group);
            }
            group.calls.add(new Call(method, site, single
                ? new FieldInsnNode(GETSTATIC, group.type.name, "i" + group.bodies.size(), Type.getReturnType(site.desc).getDescriptor())
                : new MethodInsnNode(INVOKESTATIC, group.type.name, "create", factory(group.type.name, site), false)));
            group.bodies.add(body);
        }
        groups.removeIf(group -> !finish(group));
        // A body that becomes static can answer no other caller. Each of its sites has a class of its own.
        var turned = new HashMap<String, Integer>();
        do {
            turned.clear();
            for (var group : groups) for (var call : group.calls) turned.merge(key(call), 1, Integer::sum);
        } while (groups.removeIf(group -> group.calls.stream().anyMatch(call -> turns(type, call) && !turned.get(key(call)).equals(uses.get(key(call))))));
        var opened = new HashSet<String>();
        for (var group : groups) for (var call : group.calls) {
            // Without the cast Java would load an interface of the game when it checks the caller, not when the site runs.
            String api = Type.getReturnType(call.site.desc).getInternalName();
            if (call.replacement instanceof MethodInsnNode && !api.startsWith("java/")) call.method.instructions.insert(call.site, new TypeInsnNode(CHECKCAST, api));
            call.method.instructions.set(call.site, call.replacement);
            if (((Handle) call.site.bsmArgs[1]).getOwner().equals(type.name)) opened.add(key(call));
        }
        for (var method : type.methods) if (opened.contains(method.name + method.desc) && (method.access & ACC_PRIVATE) != 0) {
            method.access &= ~ACC_PRIVATE;
            // An interface has no members that only its package sees.
            if ((type.access & ACC_INTERFACE) != 0) method.access |= ACC_PUBLIC;
            if ((method.access & ACC_STATIC) != 0 || method.name.equals("<init>")) continue;
            method.access |= ACC_STATIC;
            method.desc = "(L" + type.name + ";" + method.desc.substring(1);
            method.signature = null;
            method.parameters = null;
        }
        return groups;
    }

    /**
     * The factory names its own class as the result, never the interface. When Java builds a method into its caller, it
     * forgets which class such an interface stood for, and then it can't build in what the lambda does either.
     */
    private static String factory(String self, InvokeDynamicInsnNode site) { return Type.getMethodDescriptor(Type.getObjectType(self), Type.getArgumentTypes(site.desc)); }

    private static String key(Call call) { return ((Handle) call.site.bsmArgs[1]).getName() + ((Handle) call.site.bsmArgs[1]).getDesc(); }

    private boolean turns(ClassNode type, Call call) {
        var body = (Handle) call.site.bsmArgs[1];
        return body.getOwner().equals(type.name) && body.getTag() != H_INVOKESTATIC && body.getTag() != H_NEWINVOKESPECIAL && (find(type.name, key(call)).access & ACC_PRIVATE) != 0;
    }

    /** How often a class names each of its own methods. */
    private static Map<String, Integer> uses(ClassNode type) {
        var uses = new HashMap<String, Integer>();
        for (var method : type.methods) for (var node : method.instructions) {
            if (node instanceof MethodInsnNode call && call.owner.equals(type.name)) uses.merge(call.name + call.desc, 1, Integer::sum);
            var constants = node instanceof InvokeDynamicInsnNode site ? site.bsmArgs : node instanceof LdcInsnNode load ? new Object[]{load.cst} : new Object[0];
            for (var constant : constants) if (constant instanceof Handle handle && handle.getOwner().equals(type.name)) uses.merge(handle.getName() + handle.getDesc(), 1, Integer::sum);
        }
        return uses;
    }

    /**
     * Sites of one shape share a class. Mods can read the types of a lambda from its class, or tell two of them apart by
     * it. So each one of theirs has its own, and the game's share one only where the types are the same.
     */
    private String shape(ClassNode caller, InvokeDynamicInsnNode site) {
        String shape = site.desc + site.name + site.bsmArgs[0];
        if (!linked) return shape;
        var body = (Handle) site.bsmArgs[1];
        return caller.name.startsWith("net/minecraft/") || caller.name.startsWith("com/mojang/")
            ? shape + site.bsmArgs[2] + body.getTag() + body.getOwner() + body.getDesc() : null;
    }

    /**
     * What a class beside the caller can call instead of this body, or null. It relies on nothing but the caller, whose
     * private body opens to its package. One that belongs to an instance also turns into a static one, so that no
     * subclass can override it.
     */
    private Handle target(ClassNode caller, Handle body) {
        var member = find(body.getOwner(), body.getName() + body.getDesc());
        if (member == null) return null;
        if ((member.access & ACC_PRIVATE) != 0) {
            if (!member.owner.equals(caller.name)) return null;
            if (body.getTag() == H_INVOKESTATIC || body.getTag() == H_NEWINVOKESPECIAL) return body;
            return (member.access & ACC_SYNTHETIC) == 0 || !body.getName().startsWith("lambda$") ? null
                : new Handle(H_INVOKESTATIC, body.getOwner(), body.getName(), "(L" + body.getOwner() + ";" + body.getDesc().substring(1), body.isInterface());
        }
        return body.getTag() != H_INVOKESPECIAL && ((member.access & ACC_PUBLIC) != 0 || beside(member.owner, caller.name))
            && (beside(body.getOwner(), caller.name) || (program.type(body.getOwner()).access() & ACC_PUBLIC) != 0) ? body : null;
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

    private static boolean beside(String a, String b) {
        return Program.packageOf(a).equals(Program.packageOf(b));
    }

    private static Group open(ClassNode caller, int number, InvokeDynamicInsnNode site) {
        var group = new Group();
        group.type.version = caller.version;
        group.type.access = ACC_FINAL | ACC_SUPER | ACC_SYNTHETIC;
        group.type.name = caller.name + "$axial$" + number;
        group.type.superName = "java/lang/Object";
        group.type.interfaces = List.of(Type.getReturnType(site.desc).getInternalName());
        group.type.methods.add(new MethodNode(ACC_PUBLIC, site.name, ((Type) site.bsmArgs[0]).getDescriptor(), null, null));
        var captured = Type.getArgumentTypes(site.desc);
        for (int i = 0; i < captured.length; i++)
            group.type.fields.add(new FieldNode(ACC_PRIVATE | ACC_FINAL, "c" + i, captured[i].getDescriptor(), null, null));
        return group;
    }

    /** What the platform generates for one site: load the captures and convert each argument and the result. */
    private static InsnList body(String self, InvokeDynamicInsnNode site, Handle target) {
        Type erased = (Type) site.bsmArgs[0], actual = (Type) site.bsmArgs[2];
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
        var start = single ? new MethodNode(ACC_STATIC, "<clinit>", "()V", null, null) : new MethodNode(ACC_STATIC, "create", factory(type.name, site), null, null);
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
