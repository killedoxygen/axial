package axial;

import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import static axial.Target.Hook.*;
import static org.objectweb.asm.Opcodes.*;

/** Bind the state factory and shape accessors inside the game's original access boundary. */
final class Registry extends Adapter {
    private static final String STATE = "net/minecraft/world/level/block/state/";
    private static final String HANDLE = "Ljava/lang/invoke/MethodHandle;";
    private static final Handle LINK = new Handle(H_INVOKESTATIC, "axial/Support", "link",
        "(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;"
        + "Ljava/lang/invoke/MethodHandle;)Ljava/lang/invoke/CallSite;", false);

    Registry(ClassWriter output, String name, Target game, Target.Hook hook) {
        super(output, name, game, hook);
    }

    @Override boolean complete() {
        return edits == (hook == REGISTRY ? 2 : 1);
    }

    @Override public MethodVisitor visitMethod(int flags, String method, String desc,
                                              String signature, String[] errors) {
        MethodVisitor out = super.visitMethod(flags, method, desc, signature, errors);
        if ((hook == NEIGHBORS && desc.equals("(Ljava/util/Map;)V"))
                || (hook == WALL && desc.equals("(FFFFFF)Ljava/util/Map;"))) {
            return new MethodNode(ASM9, flags, method, desc, signature, errors) {
                @Override public void visitEnd() {
                    if (hook == WALL) wallParts(this);
                    else neighbors(this);
                    accept(out);
                }
            };
        }
        if (hook == TRANSITIONS && method.equals("createMultiPropertyStates")) return transitions(out);
        if (hook == GEOMETRY && method.equals(game.geometry.init) && desc.equals("()V")) return geometry(out);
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
        if (hook == WALL && desc.equals("(FF)Ljava/util/function/Function;")
                && method.equals(game.named ? "makeShapes" : "a")) {
            return new MethodVisitor(ASM9, out) {
                @Override public void visitInvokeDynamicInsn(String id, String type, Handle bootstrap, Object... args) {
                    super.visitInvokeDynamicInsn(id, type, bootstrap, args);
                    if (!id.equals("apply") || !bootstrap.getName().equals("metafactory")) return;
                    // Supply BlockState::getValues beside the original shape generator.
                    String state = ((Type) args[2]).getArgumentTypes()[0].getInternalName();
                    String values = game.named ? "Ljava/util/stream/Stream;" : "Ljava/util/Map;";
                    out.visitInvokeDynamicInsn("apply", "()Ljava/util/function/Function;", bootstrap, args[0],
                        new Handle(H_INVOKEVIRTUAL, state, game.named ? "getValues" : "G", "()" + values, false),
                        Type.getMethodType("(L" + state + ";)" + values));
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
        return out;
    }

    // The pinned six-float generator enumerates post and side values in five
    // nested loops. Bypass only the shape unions, leaving both waterlogged
    // entries and the material's own state keys to the original builder.
    private void wallParts(MethodNode method) {
        MethodInsnNode empty = null;
        JumpInsnNode post = null;
        for (AbstractInsnNode node : method.instructions) {
            if (node.getOpcode() == ASTORE && ((VarInsnNode) node).var == 31 && empty == null) {
                if (!(node.getPrevious() instanceof MethodInsnNode)) return;
                empty = (MethodInsnNode) node.getPrevious();
            }
            if (empty != null && node.getOpcode() == IFEQ) {
                post = (JumpInsnNode) node;
                break;
            }
        }
        if (empty == null || post == null || empty.getOpcode() != INVOKESTATIC) return;
        AbstractInsnNode join = post.label;
        while (join != null && !(join instanceof FrameNode)) join = join.getNext();
        if (join == null) return;
        // The loop frames dropped the unmodified post height after the first box.
        for (AbstractInsnNode node : method.instructions) {
            if (node instanceof FrameNode) ((FrameNode) node).local.set(3, FLOAT);
        }
        MethodNode find = wallPart(false);
        find.visitTypeInsn(CHECKCAST, Type.getReturnType(empty.desc).getInternalName());
        find.visitVarInsn(ASTORE, 31);
        find.visitVarInsn(ALOAD, 31);
        find.instructions.add(new JumpInsnNode(IFNONNULL, post.label));
        method.instructions.insertBefore(empty, find.instructions);
        MethodNode save = wallPart(true);
        save.visitInsn(POP);
        method.instructions.insert(join, save.instructions);
        edits++;
    }

    private static MethodNode wallPart(boolean save) {
        MethodNode code = new MethodNode(ASM9);
        code.visitVarInsn(FLOAD, 3);
        for (int slot = 22; slot <= 30; slot += 2) code.visitVarInsn(ALOAD, slot);
        if (save) code.visitVarInsn(ALOAD, 31);
        else code.visitInsn(ACONST_NULL);
        code.visitMethodInsn(INVOKESTATIC, "axial/Support", "wallPart",
            "(FLjava/lang/Boolean;Ljava/lang/Enum;Ljava/lang/Enum;Ljava/lang/Enum;Ljava/lang/Enum;"
            + "Ljava/lang/Object;)Ljava/lang/Object;", false);
        return code;
    }

    private void neighbors(MethodNode method) {
        String table = "com/google/common/collect/Table";
        String array = "com/google/common/collect/ArrayTable";
        FrameNode start = null;
        Handle choices = null;
        FieldInsnNode target = null;
        for (AbstractInsnNode node : method.instructions) {
            if (start == null && node instanceof FrameNode) start = (FrameNode) node;
            if (node.getOpcode() == INVOKEVIRTUAL) {
                MethodInsnNode call = (MethodInsnNode) node;
                if (call.desc.equals("()Ljava/util/Collection;") || call.desc.equals("()Ljava/util/List;"))
                    choices = new Handle(H_INVOKEVIRTUAL, call.owner, call.name, call.desc, false);
            }
            if (node.getOpcode() == PUTFIELD) target = (FieldInsnNode) node;
        }
        if (start == null || choices == null || target == null || !target.owner.equals(name)) return;
        MethodNode code = new MethodNode(ASM9);
        code.visitVarInsn(ALOAD, 0);
        code.visitVarInsn(ALOAD, 1);
        code.visitLdcInsn(choices);
        if (target.desc.equals("L" + table + ";")) {
            code.visitLdcInsn(new Handle(H_INVOKESTATIC, array, "create",
                "(Ljava/lang/Iterable;Ljava/lang/Iterable;)L" + array + ";", false));
            code.visitLdcInsn(new Handle(H_INVOKESTATIC, array, "create", "(L" + table + ";)L" + array + ";", false));
            code.visitLdcInsn(new Handle(H_INVOKEVIRTUAL, array, "put",
                "(Ljava/lang/Object;Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;", false));
        } else if (target.desc.equals("Ljava/util/Map;")) {
            code.visitLdcInsn(new Handle(H_NEWINVOKESPECIAL, "it/unimi/dsi/fastutil/objects/Reference2ObjectArrayMap",
                "<init>", "(I)V", false));
            code.visitInsn(ACONST_NULL);
            code.visitInsn(ACONST_NULL);
        } else return;
        code.visitMethodInsn(INVOKESTATIC, "axial/Neighbors", "build",
            "(Ljava/lang/Object;Ljava/util/Map;" + HANDLE + HANDLE + HANDLE + HANDLE + ")Ljava/lang/Object;", false);
        Label fallback = new Label();
        code.visitInsn(DUP);
        code.visitJumpInsn(IFNULL, fallback);
        code.visitTypeInsn(CHECKCAST, Type.getType(target.desc).getInternalName());
        code.visitVarInsn(ALOAD, 0);
        code.visitInsn(SWAP);
        code.visitFieldInsn(PUTFIELD, name, target.name, target.desc);
        code.visitInsn(RETURN);
        code.visitLabel(fallback);
        code.visitFrame(F_NEW, 2, new Object[]{name, "java/util/Map"}, 1, new Object[]{"java/lang/Object"});
        code.visitInsn(POP);
        // Keep the original refusal to initialize a state twice.
        method.instructions.insert(start, code.instructions);
        edits++;
    }

    private MethodVisitor transitions(MethodVisitor out) {
        return new MethodVisitor(ASM9, out) {
            @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                if (opcode == INVOKESTATIC && owner.equals("com/google/common/collect/Lists")
                    && id.equals("cartesianProduct") && type.startsWith("(Ljava/util/List;)")) {
                    // The pinned method has collected the property keys and value lists in slots 3 and 4.
                    String property = STATE + "properties/Property";
                    String holder = STATE + "StateHolder";
                    String factory = name + "$Factory";
                    String create = "(Ljava/lang/Object;[L" + property + ";[Ljava/lang/Comparable;)Ljava/lang/Object;";
                    out.visitVarInsn(ALOAD, 0);
                    out.visitVarInsn(ALOAD, 1);
                    out.visitVarInsn(ALOAD, 3);
                    out.visitLdcInsn(Type.getObjectType(holder));
                    out.visitLdcInsn(new Handle(H_INVOKEVIRTUAL, property, "getInternalIndex",
                        "(Ljava/lang/Comparable;)I", false));
                    out.visitLdcInsn(new Handle(H_INVOKEINTERFACE, factory, "create", create, true));
                    out.visitLdcInsn(new Handle(H_INVOKEVIRTUAL, holder, "initializeNeighbors",
                        "([[Ljava/lang/Object;)V", false));
                    out.visitMethodInsn(INVOKESTATIC, "axial/States", "build",
                        "(Ljava/util/List;Ljava/lang/Object;Ljava/lang/Object;[Ljava/lang/Object;Ljava/lang/Class;"
                        + HANDLE + HANDLE + HANDLE + ")[Ljava/lang/Object;", false);
                    Label fallback = new Label();
                    out.visitInsn(DUP);
                    out.visitJumpInsn(IFNULL, fallback);
                    out.visitMethodInsn(INVOKESTATIC, "com/google/common/collect/ImmutableList", "copyOf",
                        "([Ljava/lang/Object;)Lcom/google/common/collect/ImmutableList;", false);
                    out.visitInsn(ARETURN);
                    out.visitLabel(fallback);
                    out.visitFrame(F_NEW, 5, new Object[]{"java/lang/Object", factory, "java/util/Map",
                        "[L" + property + ";", "java/util/List"}, 1, new Object[]{"[Ljava/lang/Object;"});
                    out.visitInsn(POP);
                    out.visitVarInsn(ALOAD, 4);
                    edits++;
                }
                super.visitMethodInsn(opcode, owner, id, type, itf);
            }
        };
    }

    private MethodVisitor geometry(MethodVisitor out) {
        return new MethodVisitor(ASM9, out) {
            private final Target.Geometry binding = game.geometry;
            private final String cache = name + binding.suffix;
            private boolean pending;

            @Override public void visitTypeInsn(int opcode, String type) {
                if (opcode == NEW && type.equals(cache)) pending = true;
                else super.visitTypeInsn(opcode, type);
            }

            @Override public void visitInsn(int opcode) {
                if (pending && opcode == DUP) return;
                super.visitInsn(opcode);
            }

            @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                if (!pending || opcode != INVOKESPECIAL || !owner.equals(cache) || !id.equals("<init>")) {
                    super.visitMethodInsn(opcode, owner, id, type, itf);
                    return;
                }
                out.visitVarInsn(ALOAD, 0);
                out.visitFieldInsn(GETFIELD, name, binding.cache, "L" + cache + ";");
                out.visitFieldInsn(GETSTATIC, binding.world, binding.instance, "L" + binding.world + ";");
                out.visitFieldInsn(GETSTATIC, binding.position, binding.zero, "L" + binding.position + ";");
                out.visitLdcInsn(new Handle(H_NEWINVOKESPECIAL, cache, id, type, false));
                out.visitLdcInsn(new Handle(H_INVOKEVIRTUAL, name, binding.offset, "()Z", false));
                out.visitLdcInsn(new Handle(H_INVOKEVIRTUAL, name, binding.collision, binding.shape, false));
                out.visitLdcInsn(new Handle(H_INVOKEVIRTUAL, name, binding.support, binding.shape, false));
                out.visitMethodInsn(INVOKESTATIC, "axial/Support", "geometry",
                    "(Ljava/lang/Object;Ljava/lang/Object;Ljava/lang/Object;Ljava/lang/Object;"
                    + HANDLE + HANDLE + HANDLE + HANDLE + ")Ljava/lang/Object;", false);
                out.visitTypeInsn(CHECKCAST, cache);
                pending = false;
                edits++;
            }
        };
    }
}
