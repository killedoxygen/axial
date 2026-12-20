package axial;

import org.objectweb.asm.*;
import static org.objectweb.asm.Opcodes.*;

/** Redirect specific calls in the fingerprinted vanilla resource pipeline. */
final class Resources extends Adapter {
    Resources(ClassWriter output, String name, Target game, Target.Hook hook) {
        super(output, name, game, hook);
    }

    private static final String NORMAL = "([Lorg/joml/Vector3fc;)Lnet/minecraft/core/Direction;";
    private static final String REORDER = "([Lorg/joml/Vector3fc;[JLnet/minecraft/core/Direction;)V";

    @Override boolean complete() { return edits == 2; }

    @Override public MethodVisitor visitMethod(int flags, String method, String desc,
                                              String signature, String[] errors) {
        MethodVisitor out = super.visitMethod(flags, method, desc, signature, errors);
        return new MethodVisitor(ASM9, out) {
            @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                if (opcode == INVOKESTATIC && method.equals("listPath") && owner.equals("java/nio/file/Files")
                        && id.equals("find")) {
                    out.visitLdcInsn(Type.getObjectType(name));
                    out.visitMethodInsn(INVOKESTATIC, "axial/PackIndex", "find",
                        type.replace(")", "Ljava/lang/Class;)"), false);
                } else if (opcode == INVOKESTATIC && method.startsWith("lambda$listPath$")
                        && owner.endsWith("/IoSupplier") && id.equals("create") && type.startsWith("(Ljava/nio/file/Path;)")) {
                    out.visitInsn(DUP);
                    super.visitMethodInsn(opcode, owner, id, type, itf);
                    out.visitInsn(DUP_X1);
                    out.visitInsn(SWAP);
                    out.visitMethodInsn(INVOKESTATIC, "axial/PackIndex", "track", "(Ljava/lang/Object;Ljava/nio/file/Path;)V", false);
                } else if (opcode == INVOKESTATIC && method.equals("bakeQuad") && owner.equals(name)
                        && id.equals("calculateFacing") && type.equals(NORMAL)) {
                    // In the pinned inner baker, local 11 holds the UVs and 8 the element rotation.
                    out.visitVarInsn(ALOAD, 11);
                    out.visitVarInsn(ALOAD, 8);
                    out.visitLdcInsn(new Handle(H_INVOKESTATIC, owner, id, type, false));
                    out.visitLdcInsn(new Handle(H_INVOKESTATIC, owner, "recalculateWinding", REORDER, false));
                    out.visitMethodInsn(INVOKESTATIC, "axial/Winding", "bake",
                        "([Ljava/lang/Object;[JLjava/lang/Object;Ljava/lang/invoke/MethodHandle;"
                        + "Ljava/lang/invoke/MethodHandle;)Ljava/lang/Object;", false);
                    out.visitTypeInsn(CHECKCAST, "net/minecraft/core/Direction");
                } else if (opcode == INVOKESTATIC && method.equals("bakeQuad") && owner.equals(name)
                        && id.equals("recalculateWinding") && type.equals(REORDER)) {
                    // The combined call already applied the winding, including on a miss.
                    out.visitInsn(POP2);
                    out.visitInsn(POP);
                } else {
                    super.visitMethodInsn(opcode, owner, id, type, itf);
                    return;
                }
                edits++;
            }
        };
    }
}
