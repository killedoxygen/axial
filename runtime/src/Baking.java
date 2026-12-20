package axial;

import java.io.IOException;
import java.io.InputStream;
import java.util.Collections;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import static axial.Target.Hook.*;
import static org.objectweb.asm.Opcodes.*;

final class Baking extends Adapter {
    private static final String CACHE = "axial$modelCache";
    private static final String RULE = "axial/Models$Rule";
    private static final String DEPS = "axial/Models$Dependencies";
    private static final String MULTIMAP = "com/google/common/collect/Multimap";

    Baking(ClassWriter output, String name, Target game, Target.Hook hook) {
        super(output, name, game, hook);
    }

    @Override boolean complete() {
        switch (hook) {
            case BAKERY: return edits == 4;
            case ROOTS: return edits == (game.named ? 3 : 1);
            case QUADS: return edits == (game.version.startsWith("26.") ? 16 : 10);
            case SELECTOR: return edits == 2;
            case PARENTS: return edits == 4;
            default: return false;
        }
    }

    @Override public MethodVisitor visitMethod(int flags, String method, String desc,
                                              String signature, String[] errors) {
        MethodVisitor out = super.visitMethod(flags, method, desc, signature, errors);
        switch (hook) {
            case BAKERY:
                if (method.equals("<init>")) return cache(roots(out), DEPS);
                if ((flags & ACC_STATIC) == 0 && desc.endsWith(";)V")) return dependencies(out, desc);
                break;
            case SELECTOR:
                if (method.equals("<init>")) return cache(out, RULE);
                if (desc.endsWith(")Ljava/util/function/Predicate;")) return predicate(out, desc);
                break;
            case ROOTS:
                if (game.named && method.equals("lambda$loadBlockModels$2")) return recipes(out);
                if ((flags & ACC_STATIC) != 0 && desc.startsWith("(Ljava/util/Map;") && desc.endsWith(";"))
                    return roots(out);
                break;
            case PARENTS:
                if ((flags & ACC_STATIC) != 0 && desc.equals("(Ljava/util/List;)V")) return parents(out);
                break;
            case QUADS: return quads(out);
        }
        return out;
    }

    private MethodVisitor cache(MethodVisitor out, String type) {
        int flags = ACC_PRIVATE | ACC_SYNTHETIC | (hook == SELECTOR ? ACC_FINAL : 0);
        cv.visitField(flags, CACHE, "L" + type + ";", null, null).visitEnd();
        return new MethodVisitor(ASM9, out) {
            @Override public void visitCode() {
                super.visitCode();
                out.visitVarInsn(ALOAD, 0);
                out.visitTypeInsn(NEW, type);
                out.visitInsn(DUP);
                out.visitMethodInsn(INVOKESPECIAL, type, "<init>", "()V", false);
                out.visitFieldInsn(PUTFIELD, name, CACHE, "L" + type + ";");
                edits++;
            }

            @Override public void visitInsn(int opcode) {
                if (opcode == RETURN && hook == BAKERY) {
                    out.visitVarInsn(ALOAD, 0);
                    out.visitInsn(ACONST_NULL);
                    out.visitFieldInsn(PUTFIELD, name, CACHE, "L" + type + ";");
                    edits++;
                }
                super.visitInsn(opcode);
            }
        };
    }

    private MethodVisitor dependencies(MethodVisitor out, String desc) {
        return new MethodVisitor(ASM9, out) {
            @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                // Only the argument to model registration, never recursive lookups by resource ID.
                if (opcode == INVOKEINTERFACE && type.equals("()Ljava/util/Collection;")
                    && desc.endsWith("L" + owner + ";)V")) {
                    out.visitVarInsn(ALOAD, 0);
                    out.visitFieldInsn(GETFIELD, name, CACHE, "L" + DEPS + ";");
                    out.visitLdcInsn(new Handle(H_INVOKEINTERFACE, owner, id, type, true));
                    out.visitMethodInsn(INVOKESTATIC, DEPS, "of",
                        "(Ljava/lang/Object;L" + DEPS + ";Ljava/lang/invoke/MethodHandle;)Ljava/util/Collection;", false);
                    edits++;
                } else super.visitMethodInsn(opcode, owner, id, type, itf);
            }
        };
    }

    private MethodVisitor predicate(MethodVisitor out, String desc) {
        return new MethodVisitor(ASM9, out) {
            @Override public void visitCode() {
                super.visitCode();
                out.visitVarInsn(ALOAD, 0);
                out.visitFieldInsn(GETFIELD, name, CACHE, "L" + RULE + ";");
            }

            @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                if (opcode == INVOKEINTERFACE && id.equals("getPredicate") && type.equals(desc)) {
                    out.visitLdcInsn(new Handle(H_INVOKEINTERFACE, owner, id, type, true));
                    out.visitMethodInsn(INVOKEVIRTUAL, RULE, "compile",
                        "(Ljava/lang/Object;Ljava/lang/Object;Ljava/lang/invoke/MethodHandle;)Ljava/util/function/Predicate;", false);
                    edits++;
                } else super.visitMethodInsn(opcode, owner, id, type, itf);
            }
        };
    }

    private MethodVisitor recipes(MethodVisitor out) {
        return new MethodVisitor(ASM9, out) {
            @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                if (opcode == INVOKEVIRTUAL && id.equals("openAsReader") && type.equals("()Ljava/io/BufferedReader;")) {
                    out.visitLdcInsn(new Handle(H_INVOKEVIRTUAL, owner, id, type, false));
                    out.visitMethodInsn(INVOKESTATIC, "axial/ModelData", "open",
                        "(Ljava/lang/Object;Ljava/lang/invoke/MethodHandle;)Ljava/lang/Object;", false);
                    // The pinned loader has already converted the file ID in slot 1.
                    // Return a hit inside its exception handler, before the reader scope.
                    Label miss = new Label();
                    out.visitInsn(DUP);
                    out.visitTypeInsn(INSTANCEOF, "net/minecraft/client/resources/model/cuboid/CuboidModel");
                    out.visitJumpInsn(IFEQ, miss);
                    out.visitVarInsn(ALOAD, 1);
                    out.visitInsn(SWAP);
                    out.visitMethodInsn(INVOKESTATIC, "com/mojang/datafixers/util/Pair", "of",
                        "(Ljava/lang/Object;Ljava/lang/Object;)Lcom/mojang/datafixers/util/Pair;", false);
                    out.visitInsn(ARETURN);
                    out.visitLabel(miss);
                    out.visitFrame(F_NEW, 2, new Object[]{"java/util/Map$Entry", "net/minecraft/resources/Identifier"},
                        1, new Object[]{"java/lang/Object"});
                    out.visitTypeInsn(CHECKCAST, "java/io/Reader");
                    edits++;
                } else if (opcode == INVOKESTATIC && owner.endsWith("/CuboidModel") && id.equals("fromStream")) {
                    out.visitLdcInsn(new Handle(H_INVOKESTATIC, owner, id, type, false));
                    out.visitMethodInsn(INVOKESTATIC, "axial/ModelData", "read",
                        "(Ljava/io/Reader;Ljava/lang/invoke/MethodHandle;)Ljava/lang/Object;", false);
                    out.visitTypeInsn(CHECKCAST, owner);
                    edits++;
                } else super.visitMethodInsn(opcode, owner, id, type, itf);
            }
        };
    }

    private MethodVisitor roots(MethodVisitor out) {
        return new MethodVisitor(ASM9, out) {
            private boolean visited;

            @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                // Later versions have a separate client item pass after the block roots.
                if (!visited && owner.equals("java/util/Collection") && id.equals("forEach")) {
                    out.visitMethodInsn(INVOKESTATIC, "axial/Models", "resolve",
                        "(Ljava/util/Collection;Ljava/util/function/Consumer;)V", false);
                    visited = true;
                    edits++;
                } else super.visitMethodInsn(opcode, owner, id, type, itf);
            }
        };
    }

    private MethodVisitor parents(MethodVisitor out) {
        return new MethodVisitor(ASM9) {
            private String wrapper, parent, valid;

            @Override public void visitFieldInsn(int opcode, String owner, String id, String type) {
                if (opcode == GETFIELD && type.equals("L" + owner + ";")) {
                    wrapper = owner;
                    parent = id;
                } else if (opcode == GETFIELD && owner.equals(wrapper) && type.equals("Z")) {
                    valid = id;
                } else if (opcode != PUTFIELD || !owner.equals(wrapper) || !id.equals(valid) || !type.equals("Z")) {
                    throw new IllegalStateException("Unexpected model validation fields");
                }
                edits++;
            }

            @Override public void visitEnd() {
                if (edits != 3 || valid == null) return;
                // Compile the traversal once as Java. Bind its two fields in the
                // original method, which already has access to the private wrapper.
                try (InputStream bytes = Baking.class.getResourceAsStream("Parent.class")) {
                    ClassNode template = new ClassNode();
                    new ClassReader(bytes).accept(template, ClassReader.EXPAND_FRAMES);
                    for (MethodNode method : template.methods) {
                        if (!method.name.equals("validate") || !method.desc.equals("(Ljava/util/List;)V")) continue;
                        bind(method, template.name);
                        method.accept(out);
                        edits++;
                    }
                } catch (IOException unavailable) {
                    edits = 0;
                }
            }

            private void bind(MethodNode method, String source) {
                for (AbstractInsnNode node : method.instructions) {
                    if (node instanceof FieldInsnNode) {
                        FieldInsnNode field = (FieldInsnNode) node;
                        if (!field.owner.equals(source)) continue;
                        field.owner = wrapper;
                        if (field.name.equals("parent")) {
                            field.name = parent;
                            field.desc = "L" + wrapper + ";";
                        } else if (field.name.equals("valid")) field.name = valid;
                        else throw new IllegalStateException("Unexpected template field");
                    } else if (node instanceof TypeInsnNode) {
                        TypeInsnNode type = (TypeInsnNode) node;
                        if (type.desc.equals(source)) type.desc = wrapper;
                    } else if (node instanceof FrameNode) {
                        FrameNode frame = (FrameNode) node;
                        Collections.replaceAll(frame.local, source, wrapper);
                        Collections.replaceAll(frame.stack, source, wrapper);
                    }
                }
            }
        };
    }

    @Override public FieldVisitor visitField(int flags, String id, String type, String signature, Object value) {
        if (hook == QUADS && type.equals("L" + MULTIMAP + ";")) {
            edits++;
            return super.visitField(flags, id, "Laxial/Faces;", null, value);
        }
        return super.visitField(flags, id, type, signature, value);
    }

    private MethodVisitor quads(MethodVisitor out) {
        return new MethodVisitor(ASM9, out) {
            @Override public void visitFieldInsn(int opcode, String owner, String id, String type) {
                if (owner.equals(name) && type.equals("L" + MULTIMAP + ";")) type = "Laxial/Faces;";
                super.visitFieldInsn(opcode, owner, id, type);
            }

            @Override public void visitMethodInsn(int opcode, String owner, String id, String type, boolean itf) {
                if (owner.equals("com/google/common/collect/ArrayListMultimap") && id.equals("create")) {
                    out.visitMethodInsn(INVOKESTATIC, "axial/Faces", "create", "()Laxial/Faces;", false);
                    edits++;
                } else if (owner.equals(MULTIMAP)) {
                    out.visitMethodInsn(INVOKEVIRTUAL, "axial/Faces", id, type, false);
                    edits++;
                } else super.visitMethodInsn(opcode, owner, id, type, itf);
            }
        };
    }
}
