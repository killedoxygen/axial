package axial.link;

import org.objectweb.asm.tree.*;
import static org.objectweb.asm.Opcodes.*;

/** Exercise the actual publication boundary independently of loader discovery. */
public final class TestMembers {
    private static ClassNode owner() {
        var node = new ClassNode();
        node.visit(V17, ACC_PUBLIC, "Owner", null, "java/lang/Object", null);
        node.visitField(ACC_PRIVATE | ACC_FINAL, "value", "I", null, null);
        for (String name : new String[]{"target", "helper", "unrelated"}) {
            var method = node.visitMethod(ACC_PRIVATE | ACC_STATIC, name, "()I", null, null);
            if (name.equals("target")) method.visitMethodInsn(INVOKESTATIC, "Owner", "helper", "()I", false);
            else method.visitInsn(ICONST_0);
            method.visitInsn(IRETURN);
            method.visitMaxs(1, 0);
        }
        return node;
    }

    private static void change(ClassNode node, int index, int op) {
        var code = node.methods.get(index).instructions;
        code.set(code.getFirst(), new InsnNode(op));
    }

    public static void run() {
        var candidate = owner();
        change(candidate, 0, ICONST_1);
        candidate.visitField(ACC_PRIVATE | ACC_SYNTHETIC, "axial$test", "I", null, null);
        var live = owner();
        live.fields.get(0).access = ACC_PUBLIC;
        live.methods.get(0).access = ACC_PUBLIC | ACC_STATIC;
        change(live, 2, ICONST_2);
        assert Members.merge(live, owner(), candidate) == null;
        assert live.fields.size() == 2 && live.fields.get(0).access == ACC_PUBLIC;
        assert live.methods.get(0).access == (ACC_PUBLIC | ACC_STATIC);
        assert live.methods.get(0).instructions.getFirst().getOpcode() == ICONST_1;
        assert live.methods.get(2).instructions.getFirst().getOpcode() == ICONST_2;
        for (int conflict = 0; conflict < 4; conflict++) {
            var disputed = owner();
            if (conflict < 2) change(disputed, conflict, ICONST_3);
            if (conflict == 2) disputed.fields.get(0).desc = "J";
            if (conflict == 3) disputed.visitField(ACC_PRIVATE, "axial$test", "I", null, null);
            var original = disputed.methods.get(0).instructions;
            assert Members.merge(disputed, owner(), candidate) != null;
            assert disputed.methods.get(0).instructions == original;
            assert disputed.fields.size() == (conflict == 3 ? 2 : 1);
        }
    }
}
