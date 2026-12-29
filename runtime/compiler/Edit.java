package axial;

import java.util.*;
import java.util.stream.Stream;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/** A copy of one class. A point in the original also leads to its counterpart here. */
final class Edit {
    static final String HANDLE = "Ljava/lang/invoke/MethodHandle;";
    private static final String OBJECT = "Ljava/lang/Object;", HELPERS = "axial/runtime/";
    final ClassNode type = new ClassNode();
    private final Map<MethodNode, AbstractInsnNode[]> copies = new IdentityHashMap<>();
    private final Map<MethodNode, Set<AbstractInsnNode>> changed = new IdentityHashMap<>(), movable = new IdentityHashMap<>();
    private final Set<MethodNode> entered = Collections.newSetFromMap(new IdentityHashMap<>());
    final Program program;
    private final ClassNode pristine;

    Edit(Program program, ClassNode pristine, byte[] bytes) {
        this.program = program;
        this.pristine = pristine;
        new ClassReader(bytes).accept(type, ClassReader.SKIP_FRAMES);
        for (int i = 0; i < pristine.methods.size(); i++)
            copies.put(pristine.methods.get(i), type.methods.get(i).instructions.toArray());
    }

    private static Set<AbstractInsnNode> set(Map<MethodNode, Set<AbstractInsnNode>> points, MethodNode method) {
        return points.computeIfAbsent(method, m -> Collections.newSetFromMap(new IdentityHashMap<>()));
    }

    private AbstractInsnNode copy(Program.Point point) {
        set(changed, point.method()).add(point.at());
        return copy(point.method(), point.at());
    }

    /** A method as it is now, or null. */
    MethodNode method(String member) { return type.methods.stream().filter(method -> (method.name + method.desc).equals(member)).findFirst().orElse(null); }

    private MethodNode method(Program.Point point) { return Objects.requireNonNull(method(point.method().name + point.method().desc)); }

    private InsnList code(Program.Point point) { return method(point).instructions; }

    /** Run something first. The point is the entry of its method. */
    void enter(Program.Point point, AbstractInsnNode... added) {
        for (var node : added) code(point).insertBefore(copy(point.method(), point.at()), node);
        entered.add(point.method());
    }

    /** The changes at these points hold for any operands and in any surroundings. */
    void movable(List<Program.Point> points) {
        for (var point : points) set(movable, point.method()).add(point.at());
    }

    /** Methods that keep all of their other code, whoever wrote it. */
    Set<String> kept() {
        var kept = new HashSet<String>();
        for (var method : pristine.methods) {
            var points = set(movable, method);
            var now = method(method.name + method.desc);
            if (now != null && (entered.contains(method) || !points.isEmpty()) && points.containsAll(set(changed, method)) && kept(method, points, now))
                kept.add(method.name + method.desc);
        }
        return kept;
    }

    /** A new branch can skip some. */
    private boolean kept(MethodNode method, Set<AbstractInsnNode> points, MethodNode now) {
        var known = Collections.newSetFromMap(new IdentityHashMap<AbstractInsnNode, Boolean>());
        var left = Collections.newSetFromMap(new IdentityHashMap<AbstractInsnNode, Boolean>());
        known.addAll(List.of(copies.get(method)));
        left.addAll(List.of(now.instructions.toArray()));
        for (int i = 0; i < method.instructions.size(); i++) {
            var node = method.instructions.get(i);
            if (node.getOpcode() >= 0 && !points.contains(node) && !left.contains(copies.get(method)[i])) return false;
        }
        return left.stream().noneMatch(node -> node instanceof JumpInsnNode && !known.contains(node));
    }

    /** Methods that have other code now, in which something else can be missing. */
    Set<String> replaced() {
        var replaced = new HashSet<String>();
        for (var method : pristine.methods) {
            var now = method(method.name + method.desc);
            if (now != null && !Emitter.equal(method, now)) replaced.add(method.name + method.desc);
        }
        replaced.removeAll(kept());
        return replaced;
    }

    /** What is gone, and what the methods of the game no longer read. */
    List<Symbol> abandoned(ClassNode game) {
        var names = new HashSet<String>();
        for (var method : game.methods) names.add(method.name + method.desc);
        var before = pristine.methods.stream().filter(method -> names.contains(method.name + method.desc)).toList();
        var after = type.methods.stream().filter(method -> names.contains(method.name + method.desc)).toList();
        var found = new ArrayList<Symbol>();
        for (var method : pristine.methods) if (method(method.name + method.desc) == null) found.add(new Symbol(type.name, method.name, method.desc));
        for (var field : pristine.fields) {
            var member = new Symbol(type.name, field.name, field.desc);
            if (type.fields.stream().noneMatch(now -> now.name.equals(field.name) && now.desc.equals(field.desc))
                || Contracts.uses(before, member) > 0 && Contracts.uses(after, member) == 0) found.add(member);
        }
        return found;
    }

    private AbstractInsnNode copy(MethodNode method, AbstractInsnNode node) {
        return copies.get(method)[method.instructions.indexOf(node)];
    }

    void before(Program.Point point, AbstractInsnNode... added) {
        for (var node : added) code(point).insertBefore(copy(point), node);
    }

    void after(Program.Point point, AbstractInsnNode... added) {
        var at = copy(point);
        for (var node : added) {
            code(point).insert(at, node);
            at = node;
        }
    }

    void replace(Program.Point point, AbstractInsnNode... added) {
        before(point, added);
        code(point).remove(copy(point));
    }

    /** Give a stretch of code that leaves nothing on the stack a method of its own. In its place, the helper receives the class and that name. */
    void extract(Program.Point from, Program.Point to, String name, String helper, String call) {
        var original = method(from);
        var own = new MethodNode(ACC_PRIVATE | ACC_STATIC | ACC_SYNTHETIC, name, "()V", null, null);
        AbstractInsnNode node = new LabelNode(), last = copy(to);
        original.instructions.insertBefore(copy(from), node);
        for (var moved = node.getNext(); own.instructions.getLast() != last;) {
            var next = moved.getNext();
            if (moved.getOpcode() >= 0) {
                original.instructions.remove(moved);
                own.instructions.add(moved);
            }
            moved = next;
        }
        own.instructions.add(new InsnNode(RETURN));
        own.maxLocals = original.maxLocals;
        own.maxStack = original.maxStack;
        type.methods.add(own);
        locals(original);
        // A class of the first releases can hold no handle.
        for (var told : tell(helper, call, Type.getObjectType(type.name), name)) original.instructions.insertBefore(node, told);
    }

    /** End the method after this point. The match proved that all later code depends on it. */
    void finish(Program.Point point, AbstractInsnNode... added) {
        after(point, added);
        var code = code(point);
        while (code.getLast() != added[added.length - 1]) code.remove(code.getLast());
        locals(method(point));
    }

    /** Install a bound template. Its bodies replace those of the members they name and its helpers join the class. */
    void link(Template template) {
        for (var body : template.methods()) {
            var original = method(body.name + body.desc);
            if (original == null) {
                type.methods.add(body);
                continue;
            }
            if (((original.access ^ body.access) & ACC_STATIC) != 0) throw new Contracts.Refused(Contracts.Reason.ACCESS, body.name);
            original.instructions = body.instructions;
            original.tryCatchBlocks = body.tryCatchBlocks;
            original.maxLocals = body.maxLocals;
            original.maxStack = body.maxStack;
            locals(original);
        }
    }

    // Debug ranges end with the code that they describe.
    private static void locals(MethodNode method) {
        method.localVariables = null;
        method.visibleLocalVariableAnnotations = method.invisibleLocalVariableAnnotations = null;
    }

    /** Create or call the helper type in place of the original, with the same operands. */
    void redirect(Program.Point point, String helper) {
        var node = copy(point);
        if (node instanceof TypeInsnNode create) create.desc = HELPERS + helper;
        else ((MethodInsnNode) node).owner = HELPERS + helper;
    }

    /** The helper receives the original operands, any texts, types or handles and a handle to the original call. */
    void wrap(Program.Point point, String helper, String name, Object... constants) {
        var code = code(point);
        var call = (MethodInsnNode) copy(point);
        var arguments = new StringBuilder();
        if (call.getOpcode() != INVOKESTATIC) arguments.append(erase(Type.getObjectType(call.owner)));
        for (var argument : Type.getArgumentTypes(call.desc)) arguments.append(erase(argument));
        for (Object constant : constants) code.insertBefore(call, new LdcInsnNode(constant));
        Type result = Type.getReturnType(call.desc);
        String returns = erase(result);
        code.insertBefore(call, new LdcInsnNode(handle(call)));
        if (!returns.equals(result.getDescriptor())) code.insert(call, new TypeInsnNode(CHECKCAST, result.getInternalName()));
        code.set(call, helper(helper, name, "(" + arguments + types(constants) + HANDLE + ")" + returns));
    }

    private static String types(Object... constants) {
        var types = new StringBuilder();
        for (Object constant : constants)
            types.append(constant instanceof Type ? "Ljava/lang/Class;" : constant instanceof Handle ? HANDLE : "Ljava/lang/String;");
        return types.toString();
    }

    /** A helper that receives nothing but texts, types and handles. */
    static AbstractInsnNode[] tell(String helper, String name, Object... constants) {
        return Stream.concat(Arrays.stream(constants).map(LdcInsnNode::new),
            Stream.of(helper(helper, name, "(" + types(constants) + ")V"))).toArray(AbstractInsnNode[]::new);
    }

    // Helpers never link against game or library types.
    private static String erase(Type type) {
        return type.getSort() < Type.ARRAY || type.getInternalName().startsWith("java/") ? type.getDescriptor() : OBJECT;
    }

    /** Load a parameter that nothing in the method replaces. */
    VarInsnNode parameter(Program.Point point, int index) {
        var arguments = Type.getArgumentTypes(point.method().desc);
        int slot = (point.method().access & ACC_STATIC) != 0 ? 0 : 1;
        for (int i = 0; i < index; i++) slot += arguments[i].getSize();
        for (var node : point.method().instructions)
            if (node instanceof VarInsnNode store && store.var == slot && store.getOpcode() >= ISTORE || node instanceof IincInsnNode step && step.var == slot)
                throw new Contracts.Refused(Contracts.Reason.BEHAVIOR, point.toString());
        return new VarInsnNode(arguments[index].getOpcode(ILOAD), slot);
    }

    /** An array of class constants. */
    AbstractInsnNode[] types(List<String> names) {
        var nodes = new ArrayList<AbstractInsnNode>(List.of(new IntInsnNode(BIPUSH, names.size()), new TypeInsnNode(ANEWARRAY, "java/lang/Class")));
        for (int i = 0; i < names.size(); i++) {
            program.accessible(type.name, names.get(i), program.type(names.get(i)).access(), names.get(i));
            nodes.addAll(List.of(new InsnNode(DUP), new IntInsnNode(BIPUSH, i), new LdcInsnNode(Type.getObjectType(names.get(i))), new InsnNode(AASTORE)));
        }
        return nodes.toArray(AbstractInsnNode[]::new);
    }

    /** A handle to a method that this class declares. */
    LdcInsnNode handle(Symbol symbol) {
        var method = Objects.requireNonNull(method(symbol.name() + symbol.descriptor()));
        return new LdcInsnNode(new Handle((method.access & ACC_STATIC) != 0 ? H_INVOKESTATIC : H_INVOKEVIRTUAL,
            type.name, method.name, method.desc, false));
    }

    /** Drop a member that the match proved unused after this edit. */
    void remove(Symbol member) {
        type.fields.removeIf(f -> f.name.equals(member.name()) && f.desc.equals(member.descriptor()));
        type.methods.removeIf(m -> m.name.equals(member.name()) && m.desc.equals(member.descriptor()));
    }

    /** Add state that only this edit uses. */
    Symbol field(String name, String desc) { return field(ACC_PRIVATE | ACC_SYNTHETIC, name, desc); }
    /** Add state that another class of the same capability fills. */
    Symbol shared(String name, String desc) { return field(ACC_SYNTHETIC, name, desc); }
    /** Add state that classes of the same capability in other packages use. */
    Symbol open(String name, String desc) { return field(ACC_PUBLIC | ACC_SYNTHETIC, name, desc); }
    Symbol constant(String name, String desc) { return field(ACC_PRIVATE | ACC_STATIC | ACC_FINAL | ACC_SYNTHETIC, name, desc); }

    private Symbol field(int access, String name, String desc) {
        type.fields.add(new FieldNode(access, name, desc, null, null));
        return new Symbol(type.name, name, desc);
    }

    FieldInsnNode get(Symbol field) { return access(field, GETSTATIC, GETFIELD); }
    FieldInsnNode put(Symbol field) { return access(field, PUTSTATIC, PUTFIELD); }

    private FieldInsnNode access(Symbol field, int shared, int instance) {
        var declared = field.owner().equals(type.name) ? type : program.code(field.owner());
        boolean constant = declared.fields.stream().anyMatch(f -> (f.access & ACC_STATIC) != 0
            && f.name.equals(field.name()) && f.desc.equals(field.descriptor()));
        return new FieldInsnNode(constant ? shared : instance, field.owner(), field.name(), field.descriptor());
    }

    /** Call a pristine method the way its declaration requires. */
    MethodInsnNode call(Symbol method) {
        int access = method.owner().startsWith("java/") ? ACC_PUBLIC : program.method(method).access;
        boolean api = program.type(method.owner()).isInterface();
        int opcode = (access & ACC_STATIC) != 0 ? INVOKESTATIC : (access & ACC_PRIVATE) != 0 || method.name().equals("<init>")
            ? INVOKESPECIAL : api ? INVOKEINTERFACE : INVOKEVIRTUAL;
        return new MethodInsnNode(opcode, method.owner(), method.name(), method.descriptor(), api);
    }

    /** A handle to a pristine field or method. */
    LdcInsnNode reader(Symbol member) {
        return new LdcInsnNode(member.descriptor().startsWith("(") ? handle(call(member))
            : new Handle(H_GETFIELD, member.owner(), member.name(), member.descriptor(), false));
    }

    static MethodInsnNode helper(String owner, String name, String desc) {
        return new MethodInsnNode(INVOKESTATIC, HELPERS + owner, name, desc, false);
    }

    static Handle handle(MethodInsnNode call) {
        int kind = switch (call.getOpcode()) {
            case INVOKESTATIC -> H_INVOKESTATIC;
            case INVOKEINTERFACE -> H_INVOKEINTERFACE;
            case INVOKEVIRTUAL -> H_INVOKEVIRTUAL;
            case INVOKESPECIAL -> H_INVOKESPECIAL;
            default -> throw new IllegalArgumentException("UNSUPPORTED_CALL");
        };
        return new Handle(kind, call.owner, call.name, call.desc, call.itf);
    }
}
