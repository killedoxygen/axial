package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/** A private copy of one class. Points in the pristine program address their counterparts here. */
final class Edit {
    static final String HANDLE = "Ljava/lang/invoke/MethodHandle;";
    private static final String OBJECT = "Ljava/lang/Object;", HELPERS = "axial/runtime/";
    final ClassNode type = new ClassNode();
    private final Map<MethodNode, AbstractInsnNode[]> copies = new IdentityHashMap<>();

    Edit(ClassNode pristine, byte[] bytes) {
        new ClassReader(bytes).accept(type, ClassReader.SKIP_FRAMES);
        for (int i = 0; i < pristine.methods.size(); i++)
            copies.put(pristine.methods.get(i), type.methods.get(i).instructions.toArray());
    }

    private AbstractInsnNode copy(Program.Point point) {
        return copies.get(point.method())[point.method().instructions.indexOf(point.at())];
    }

    private InsnList code(Program.Point point) {
        for (var method : type.methods)
            if (method.name.equals(point.method().name) && method.desc.equals(point.method().desc)) return method.instructions;
        throw new IllegalArgumentException("UNKNOWN_METHOD");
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

    /** Create or call the helper type in place of the original, with the same operands. */
    void redirect(Program.Point point, String helper) {
        var node = copy(point);
        if (node instanceof TypeInsnNode create) create.desc = HELPERS + helper;
        else ((MethodInsnNode) node).owner = HELPERS + helper;
    }

    void wrap(Program.Point point, String helper, String name, String... constants) {
        wrap(code(point), (MethodInsnNode) copy(point), helper, name, constants);
    }

    /** The helper receives the original operands, any constants and a handle to the original call. */
    static void wrap(InsnList code, MethodInsnNode call, String helper, String name, String... constants) {
        var arguments = new StringBuilder("(");
        if (call.getOpcode() != INVOKESTATIC) arguments.append(erase(Type.getObjectType(call.owner)));
        for (var argument : Type.getArgumentTypes(call.desc)) arguments.append(erase(argument));
        for (String constant : constants) {
            arguments.append("Ljava/lang/String;");
            code.insertBefore(call, new LdcInsnNode(constant));
        }
        Type result = Type.getReturnType(call.desc);
        boolean object = result.getSort() >= Type.ARRAY;
        code.insertBefore(call, new LdcInsnNode(handle(call)));
        if (object) code.insert(call, new TypeInsnNode(CHECKCAST, result.getInternalName()));
        code.set(call, helper(helper, name, arguments + HANDLE + ")" + (object ? OBJECT : result.getDescriptor())));
    }

    // Helpers never link against game or library types.
    private static String erase(Type type) {
        return type.getSort() < Type.ARRAY || type.getInternalName().startsWith("java/") ? type.getDescriptor() : OBJECT;
    }

    /** A handle to a method that this class declares. */
    LdcInsnNode handle(Names.Symbol symbol) {
        for (var method : type.methods)
            if (method.name.equals(symbol.name()) && method.desc.equals(symbol.descriptor()))
                return new LdcInsnNode(new Handle((method.access & ACC_STATIC) != 0 ? H_INVOKESTATIC : H_INVOKEVIRTUAL,
                    type.name, method.name, method.desc, false));
        throw new IllegalArgumentException("UNKNOWN_METHOD");
    }

    FieldInsnNode read(Names.Symbol constant) {
        return new FieldInsnNode(GETSTATIC, constant.owner(), constant.name(), constant.descriptor());
    }

    static MethodInsnNode helper(String owner, String name, String desc) {
        return new MethodInsnNode(INVOKESTATIC, HELPERS + owner, name, desc, false);
    }

    static Handle handle(MethodInsnNode call) {
        int kind = switch (call.getOpcode()) {
            case INVOKESTATIC -> H_INVOKESTATIC;
            case INVOKEINTERFACE -> H_INVOKEINTERFACE;
            case INVOKEVIRTUAL -> H_INVOKEVIRTUAL;
            default -> throw new IllegalArgumentException("UNSUPPORTED_CALL");
        };
        return new Handle(kind, call.owner, call.name, call.desc, call.itf);
    }
}
