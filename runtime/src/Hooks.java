package axial;

import org.objectweb.asm.*;
import static axial.Target.Hook.*;
import static org.objectweb.asm.Opcodes.*;

final class Hooks extends Adapter {
    private static final String IMAGE = "com/mojang/blaze3d/platform/NativeImage";
    private static final Handle LINK = new Handle(H_INVOKESTATIC, "axial/Support", "link",
        "(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;"
        + "Ljava/lang/invoke/MethodHandle;)Ljava/lang/invoke/CallSite;", false);
    private boolean fastTitle;

    Hooks(ClassWriter output, String name, Target game, Target.Hook hook) {
        super(output, name, game, hook);
    }

    @Override boolean complete() {
        if (hook == TITLE) return edits == game.titleReturns && fastTitle == (game.fadeIn != null);
        return edits == (hook == REGISTRY || hook == MIPMAP ? 2 : 1);
    }

    @Override public MethodVisitor visitMethod(int flags, String method, String desc,
                                              String signature, String[] errors) {
        MethodVisitor out = super.visitMethod(flags, method, desc, signature, errors);
        if (hook == REGISTRY && method.equals(game.bootstrap) && desc.equals("()V")) {
            return new MethodVisitor(ASM9, out) {
                private int returns;

                @Override public void visitCode() {
                    super.visitCode();
                    out.visitMethodInsn(INVOKESTATIC, "axial/Support", "begin", "()V", false);
                    edits++;
                }

                @Override public void visitInsn(int opcode) {
                    // The first return is the already-bootstrapped guard.
                    if (opcode == RETURN && ++returns == 2) {
                        out.visitMethodInsn(INVOKESTATIC, "axial/Support", "finish", "()V", false);
                        edits++;
                    }
                    super.visitInsn(opcode);
                }
            };
        }
        if (hook == OVERLAY && (flags & ACC_STATIC) == 0) {
            return new MethodVisitor(ASM9, out) {
                @Override public void visitLdcInsn(Object value) {
                    // This divisor is read only after Minecraft starts its exit animation.
                    if (Float.valueOf(1000).equals(value)) {
                        out.visitVarInsn(ALOAD, 0);
                        out.visitVarInsn(ALOAD, 0);
                        out.visitFieldInsn(GETFIELD, name, game.fadeIn, "Z");
                        out.visitMethodInsn(INVOKESTATIC, "axial/Menu", "overlayDuration", "(Ljava/lang/Object;Z)F", false);
                        edits++;
                    } else super.visitLdcInsn(value);
                }
            };
        }
        if (hook == WALL && method.equals("makeShapes") && desc.equals("(FF)Ljava/util/function/Function;")) {
            return new MethodVisitor(ASM9, out) {
                @Override public void visitInvokeDynamicInsn(String id, String type, Handle bootstrap, Object... args) {
                    super.visitInvokeDynamicInsn(id, type, bootstrap, args);
                    if (!id.equals("apply") || !bootstrap.getName().equals("metafactory")) return;
                    // Supply BlockState::getValues beside the original shape generator.
                    String state = "net/minecraft/world/level/block/state/BlockState";
                    out.visitInvokeDynamicInsn("apply", "()Ljava/util/function/Function;", bootstrap, args[0],
                        new Handle(H_INVOKEVIRTUAL, state, "getValues", "()Ljava/util/stream/Stream;", false),
                        Type.getMethodType("(L" + state + ";)Ljava/util/stream/Stream;"));
                    out.visitVarInsn(FLOAD, 1);
                    out.visitVarInsn(FLOAD, 2);
                    out.visitMethodInsn(INVOKESTATIC, "axial/Support", "wall",
                        "(Ljava/util/function/Function;Ljava/util/function/Function;FF)Ljava/util/function/Function;", false);
                    edits++;
                }
            };
        }
        if (hook == FACE_TEST) {
            return new MethodVisitor(ASM9, out) {
                @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                    if (opcode == INVOKESTATIC && owner.equals(game.shapes) && id.equals(game.join)
                        && type.endsWith(")Z")) {
                        out.visitInvokeDynamicInsn("support", type, LINK, new Handle(H_INVOKESTATIC, owner, id, type, itf));
                        edits++;
                    } else super.visitMethodInsn(opcode, owner, id, type, itf);
                }
            };
        }
        if (hook == MIPMAP && method.equals("generateMipLevels")) {
            return new MethodVisitor(ASM9, out) {
                @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                    if (opcode != INVOKESTATIC || !owner.equals("com/mojang/blaze3d/platform/TextureUtil")
                        || !id.equals("solidify") || !type.equals("(L" + IMAGE + ";)V")) {
                        super.visitMethodInsn(opcode, owner, id, type, itf);
                        return;
                    }
                    // Copy via NativeImage and use its checked setter. No native pointer escapes.
                    out.visitInsn(DUP);
                    out.visitInsn(DUP);
                    out.visitMethodInsn(INVOKEVIRTUAL, IMAGE, "getWidth", "()I", false);
                    out.visitInsn(SWAP);
                    out.visitMethodInsn(INVOKEVIRTUAL, IMAGE, "getPixelsABGR", "()[I", false);
                    out.visitLdcInsn(new Handle(H_INVOKEVIRTUAL, IMAGE, "setPixelABGR", "(III)V", false));
                    out.visitMethodInsn(INVOKESTATIC, "axial/Textures", "fillTransparentPixels",
                        "(Ljava/lang/Object;I[ILjava/lang/invoke/MethodHandle;)V", false);
                    edits++;
                }
            };
        }
        if (hook == MIPMAP && method.equals("alphaTestCoverage") && desc.equals("(L" + IMAGE + ";FF)F")) {
            return new MethodVisitor(ASM9, out) {
                @Override public void visitVarInsn(int opcode, int slot) {
                    // In this exact build, 9..12 hold the four clamped alphas,
                    // 13 the sample count and 14 the row of the 4x4 grid.
                    if (opcode == ISTORE && slot == 14) {
                        out.visitInsn(POP);
                        for (int i = 9; i <= 12; i++) out.visitVarInsn(FLOAD, i);
                        out.visitVarInsn(FLOAD, 1);
                        out.visitMethodInsn(INVOKESTATIC, "axial/Coverage", "samples", "(FFFFF)I", false);
                        out.visitInsn(DUP);
                        out.visitMethodInsn(INVOKESTATIC, "axial/Coverage", "covered", "(I)F", false);
                        out.visitVarInsn(FSTORE, 13);
                        out.visitMethodInsn(INVOKESTATIC, "axial/Coverage", "firstRow", "(I)I", false);
                        edits++;
                    }
                    super.visitVarInsn(opcode, slot);
                }
            };
        }
        Target.Screen screen = game.screen;
        if ((hook == TITLE || hook == PAUSE) && method.equals(screen.render)
            && desc.equals(screen.descriptor())) return menu(out, screen);
        return out;
    }

    private MethodVisitor menu(MethodVisitor out, Target.Screen screen) {
        Object[] args = screen.classic ? new Object[]{name, INTEGER, INTEGER}
            : screen.cursor ? new Object[]{name, screen.graphics}
            : new Object[]{name, screen.graphics, INTEGER, INTEGER};
        return new MethodVisitor(ASM9, out) {
            @Override public void visitLdcInsn(Object value) {
                // Older titles also use 1000 for their looping splash animation.
                if (hook == TITLE && game.fadeIn != null && !fastTitle
                    && (Float.valueOf(1000).equals(value) || Float.valueOf(2000).equals(value))) {
                    fastTitle = true;
                    out.visitVarInsn(ALOAD, 0);
                    out.visitLdcInsn(value);
                    out.visitMethodInsn(INVOKESTATIC, "axial/Menu", "titleDuration", "(Ljava/lang/Object;F)F", false);
                } else super.visitLdcInsn(value);
            }

            @Override public void visitFrame(int type, int locals, Object[] local, int depth, Object[] stack) {
                // Preserve the argument prefix through every branch, including
                // intermediate frames that drop just the mouse coordinates.
                if (locals < args.length) {
                    local = args;
                    locals = args.length;
                }
                super.visitFrame(type, locals, local, depth, stack);
            }

            @Override public void visitInsn(int opcode) {
                if (opcode == RETURN) {
                    edits++;
                    // Some titles return early while their controls are still transparent.
                    if (hook == PAUSE || edits == game.titleReturns) drawMenu(out, screen);
                }
                super.visitInsn(opcode);
            }
        };
    }

    private void drawMenu(MethodVisitor out, Target.Screen screen) {
        out.visitVarInsn(ALOAD, 0);
        out.visitVarInsn(ALOAD, screen.classic ? 0 : 1);
        out.visitVarInsn(ALOAD, 0);
        out.visitFieldInsn(GETFIELD, name, screen.fontField, "L" + screen.font + ";");
        if (screen.cursor) {
            for (String coordinate : new String[]{"mouseX", "mouseY"}) {
                out.visitVarInsn(ALOAD, 1);
                out.visitMethodInsn(INVOKEVIRTUAL, screen.graphics, coordinate, "()I", false);
            }
        } else {
            out.visitVarInsn(ILOAD, screen.classic ? 1 : 2);
            out.visitVarInsn(ILOAD, screen.classic ? 2 : 3);
        }
        if (hook == PAUSE && screen.visible != null) {
            out.visitVarInsn(ALOAD, 0);
            out.visitFieldInsn(GETFIELD, name, screen.visible, "Z");
        } else out.visitInsn(ICONST_1);
        out.visitMethodInsn(INVOKESTATIC, "axial/Menu", "draw",
            "(Ljava/lang/Object;Ljava/lang/Object;Ljava/lang/Object;IIZ)V", false);
    }
}
