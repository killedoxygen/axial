package axial;

import org.objectweb.asm.*;
import org.objectweb.asm.tree.MethodNode;
import static axial.Target.Hook.*;
import static org.objectweb.asm.Opcodes.*;

final class Loading extends Adapter {
    Loading(ClassWriter output, String name, Target game, Target.Hook hook) {
        super(output, name, game, hook);
    }

    @Override boolean complete() {
        if (hook == UNIHEX && game.named) return edits == 2;
        if (hook == CLIENT || hook == LOAD) {
            int callbacks = Gameplay.DIAGNOSTICS ? 2 : 1;
            return edits == callbacks + (hook == LOAD ? 1 : 0);
        }
        return edits == (hook == ENTRY ? 2 : 1);
    }

    @Override public MethodVisitor visitMethod(int flags, String method, String desc,
                                              String signature, String[] errors) {
        MethodVisitor out = super.visitMethod(flags, method, desc, signature, errors);
        if ((hook == LOAD || hook == CLIENT) && (flags & ACC_STATIC) == 0) {
            boolean frame = method.equals(game.gameplay.frame) && desc.equals("(Z)V");
            boolean tick = Gameplay.DIAGNOSTICS && method.equals(game.gameplay.tick) && desc.equals("()V");
            if (frame || tick) {
                edits++;
                return new MethodVisitor(ASM9, out) {
                    @Override public void visitCode() {
                        super.visitCode();
                        if (frame) {
                            out.visitVarInsn(ALOAD, 0);
                            out.visitInvokeDynamicInsn("frame", "(Ljava/lang/Object;)V",
                                new Handle(H_INVOKESTATIC, "axial/Minecraft", "linkFrame",
                                    "(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;"
                                    + "Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/CallSite;", false));
                        } else sample(true);
                    }

                    @Override public void visitInsn(int opcode) {
                        if (tick && opcode == RETURN) sample(false);
                        super.visitInsn(opcode);
                    }

                    private void sample(boolean start) {
                        out.visitInsn(start ? ICONST_1 : ICONST_0);
                        out.visitMethodInsn(INVOKESTATIC, "axial/Minecraft", "tick", "(Z)V", false);
                    }
                };
            }
        }
        if (hook == LOAD && method.equals("<init>")) {
            return new MethodNode(ASM9, flags, method, desc, signature, errors) {
                @Override public void visitEnd() {
                    InitialReload.schedule(instructions);
                    accept(out);
                    edits++;
                }
            };
        }
        if (hook == ENTRY && method.equals("main") && desc.equals("([Ljava/lang/String;)V")) {
            return new MethodVisitor(ASM9, out) {
                @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                    boolean libraries = owner.equals("com/mojang/blaze3d/platform/NativeLibrariesBootstrap")
                        && id.equals("loadLibraries");
                    if (opcode == INVOKESTATIC && type.equals("()V") && libraries) {
                        out.visitLdcInsn(new Handle(H_INVOKESTATIC, owner, id, type, false));
                        out.visitMethodInsn(INVOKESTATIC, "axial/Startup", "load", "(Ljava/lang/invoke/MethodHandle;)V", false);
                        edits++;
                    } else super.visitMethodInsn(opcode, owner, id, type, itf);
                }

                @Override public void visitFieldInsn(int opcode, String owner, String id, String type) {
                    if (opcode == GETSTATIC && owner.equals("net/minecraft/util/datafix/DataFixTypes")
                        && id.equals("TYPES_FOR_LEVEL_LIST")) {
                        out.visitMethodInsn(INVOKESTATIC, "axial/Startup", "check", "()V", false);
                        edits++;
                    }
                    super.visitFieldInsn(opcode, owner, id, type);
                }
            };
        }
        if (hook == UNIHEX && game.named && method.equals("readFromStream")
                && desc.equals("(Ljava/io/InputStream;L" + name + "$ReaderOutput;)V")) {
            return new MethodVisitor(ASM9, out) {
                @Override public void visitCode() {
                    super.visitCode();
                    out.visitVarInsn(ALOAD, 0);
                    out.visitVarInsn(ALOAD, 1);
                    out.visitLdcInsn(Type.getObjectType(name));
                    out.visitMethodInsn(INVOKESTATIC, "axial/Glyphs", "read",
                        "(Ljava/io/InputStream;Ljava/lang/Object;Ljava/lang/Class;)Ljava/io/InputStream;", false);
                    out.visitVarInsn(ASTORE, 0);
                    edits++;
                }
            };
        }
        if (hook == UNIHEX && desc.equals("(IB)I") && (flags & ACC_STATIC) != 0) {
            return new MethodVisitor(ASM9, out) {
                @Override public void visitCode() {
                    super.visitCode();
                    // Keep the game's exact exception and line number for malformed input.
                    Label invalid = new Label();
                    out.visitVarInsn(ILOAD, 1);
                    out.visitMethodInsn(INVOKESTATIC, "axial/Fonts", "digit", "(B)I", false);
                    out.visitInsn(DUP);
                    out.visitJumpInsn(IFLT, invalid);
                    out.visitInsn(IRETURN);
                    out.visitLabel(invalid);
                    out.visitFrame(F_NEW, 2, new Object[]{INTEGER, INTEGER}, 1, new Object[]{INTEGER});
                    out.visitInsn(POP);
                    edits++;
                }
            };
        }
        if (hook == FONT && desc.equals(game.fonts.descriptor)) {
            return new MethodVisitor(ASM9, out) {
                @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                    if (opcode == INVOKEINTERFACE && owner.equals("java/util/List") && id.equals("iterator")) {
                        Fonts fonts = game.fonts;
                        if (fonts.conditional == null) out.visitInsn(ACONST_NULL);
                        else out.visitLdcInsn(new Handle(H_INVOKEVIRTUAL, fonts.conditional,
                            game.named ? "provider" : "a", "()L" + fonts.provider + ";", false));
                        out.visitMethodInsn(INVOKESTATIC, "axial/Fonts", "warmup",
                            "(Ljava/util/List;Ljava/lang/invoke/MethodHandle;)Ljava/util/Iterator;", false);
                        edits++;
                    } else super.visitMethodInsn(opcode, owner, id, type, itf);
                }
            };
        }
        if (hook == TEXTURE && method.equals("readResource")
            && desc.equals("(Ljava/io/InputStream;)Ljava/nio/ByteBuffer;")) {
            return new MethodVisitor(ASM9, out) {
                @Override public void visitFrame(int type, int locals, Object[] local, int depth, Object[] stack) {
                    // Some clients discard the input slot after creating the channel.
                    if (locals > 0 && TOP.equals(local[0])) local[0] = "java/io/InputStream";
                    super.visitFrame(type, locals, local, depth, stack);
                }

                @Override public void visitIntInsn(int opcode, int operand) {
                    if (opcode == SIPUSH && operand == 8192) {
                        out.visitVarInsn(ALOAD, 0);
                        out.visitMethodInsn(INVOKESTATIC, "axial/Textures", "initialSize", "(Ljava/io/InputStream;)I", false);
                        edits++;
                    } else super.visitIntInsn(opcode, operand);
                }
            };
        }
        if (hook == RESOURCE && desc.equals("()Ljava/io/BufferedReader;")) {
            return new MethodVisitor(ASM9, out) {
                @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                    if (opcode == INVOKESPECIAL && owner.equals("java/io/BufferedReader")
                        && id.equals("<init>") && type.equals("(Ljava/io/Reader;)V")) {
                        // Most model JSON fits in a few hundred characters. Larger reads
                        // can go straight into the parser's own buffer.
                        out.visitIntInsn(SIPUSH, 512);
                        type = "(Ljava/io/Reader;I)V";
                        edits++;
                    }
                    super.visitMethodInsn(opcode, owner, id, type, itf);
                }
            };
        }
        return out;
    }
}
