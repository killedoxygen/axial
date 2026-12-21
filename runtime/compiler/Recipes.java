package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import static axial.Resources.*;
import static org.objectweb.asm.Opcodes.*;

/** The initial reload owns the entire lifetime of the recipe exchange. */
final class Recipes {
    static void glyphs(Contracts c, ClassNode type) {
        String output = UNIHEX + "$ReaderOutput";
        var read = c.method(UNIHEX, "readFromStream", ACC_STATIC, "(Ljava/io/InputStream;L" + output + ";)V");
        var code = new InsnList();
        code.add(new VarInsnNode(ALOAD, 0));
        code.add(new VarInsnNode(ALOAD, 1));
        for (var ctor : List.of(Map.entry("Byte", "([B)V"), Map.entry("Short", "([S)V"), Map.entry("Int", "([II)V"))) {
            String name = UNIHEX + "$" + ctor.getKey() + "Contents";
            c.method(name, "<init>", ACC_PRIVATE, ctor.getValue());
            code.add(new LdcInsnNode(new Handle(H_NEWINVOKESPECIAL, c.names.type(name), "<init>", ctor.getValue(), false)));
        }
        var accept = c.method(output, "accept", ACC_PUBLIC | ACC_ABSTRACT, "(IL" + UNIHEX + "$LineData;)V");
        code.add(new LdcInsnNode(new Handle(H_INVOKEINTERFACE, c.names.type(output), accept.name(), accept.descriptor(), true)));
        code.add(new LdcInsnNode(Type.getObjectType(c.type("net/minecraft/util/FastBufferedInputStream").name)));
        code.add(helper("Glyphs", "read", "(Ljava/io/InputStream;Ljava/lang/Object;" + HANDLE.repeat(4) + "Ljava/lang/Class;)Ljava/io/InputStream;"));
        code.add(new VarInsnNode(ASTORE, 0));
        method(type, read).instructions.insert(code);
    }
    static String winding(Contracts c) {
        String owner = "net/minecraft/client/resources/model/cuboid/FaceBakery";
        String face = "net/minecraft/core/Direction";
        String positions = "[Lorg/joml/Vector3fc;";
        var type = c.replace(owner);
        var normal = c.method(owner, "calculateFacing", ACC_PRIVATE | ACC_STATIC, "(" + positions + ")L" + face + ";");
        var order = c.method(owner, "recalculateWinding", ACC_PRIVATE | ACC_STATIC, "(" + positions + "[JL" + face + ";)V");
        int count = 0;
        for (var bake : type.methods) {
            if (!bake.name.equals("bakeQuad")) continue;
            var code = bake.instructions;
            for (var instruction : code.toArray()) {
                if (!(instruction instanceof MethodInsnNode call) || !call.owner.equals(type.name)
                        || !call.name.equals(normal.name()) || !call.desc.equals(normal.descriptor())) continue;
                // Check the whole two-call branch before combining facing and winding.
                var args = Type.getArgumentTypes(bake.desc);
                expect(args.length == 9 && args[8].getInternalName().equals("net/minecraft/client/resources/model/cuboid/CuboidRotation")
                    && call.getPrevious() instanceof VarInsnNode v && v.var == 10, owner);
                var next = call.getNext();
                LabelNode end = null;
                for (int step : new int[]{13, 8, IFNONNULL, 13, IFNULL, 10, 11, 13}) {
                    if (step == IFNULL || step == IFNONNULL) {
                        expect(next instanceof JumpInsnNode jump && next.getOpcode() == step
                            && (end == null || end == jump.label), owner);
                        end = ((JumpInsnNode) next).label;
                    } else expect(next instanceof VarInsnNode v && v.var == step, owner);
                    next = next.getNext();
                }
                expect(next instanceof MethodInsnNode fix && fix.owner.equals(type.name)
                    && fix.name.equals(order.name()) && fix.desc.equals(order.descriptor()) && next.getNext() == end, owner);
                var replacement = new InsnList();
                replacement.add(new VarInsnNode(ALOAD, 11));
                replacement.add(new VarInsnNode(ALOAD, 8));
                for (var op : List.of(normal, order))
                    replacement.add(new LdcInsnNode(new Handle(H_INVOKESTATIC, type.name, op.name(), op.descriptor(), false)));
                replacement.add(helper("Winding", "bake", "([Ljava/lang/Object;[JLjava/lang/Object;" + HANDLE.repeat(2) + ")Ljava/lang/Object;"));
                replacement.add(new TypeInsnNode(CHECKCAST, face));
                replacement.add(new VarInsnNode(ASTORE, 13));
                code.insertBefore(call, replacement);
                while (end.getPrevious() != call) code.remove(end.getPrevious());
                code.remove(call);
                count++;
            }
        }
        expect(count == 1, owner);
        return "axis_aligned";
    }
}
