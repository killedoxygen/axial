package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import static axial.Resources.*;
import static org.objectweb.asm.Opcodes.*;

/** The initial reload owns the entire lifetime of the recipe exchange. */
final class Recipes {
    private static final String BASE = PACK + "resources/";
    private static final String FUTURE = "Ljava/util/concurrent/CompletableFuture;";

    static String reload(Contracts c) {
        String manager = BASE + "ReloadableResourceManager", result = BASE + "ReloadInstance";
        boolean split = (c.type(manager).access & ACC_INTERFACE) != 0;
        String owner = split ? BASE + "SimpleReloadableResourceManager" : manager;
        var type = c.replace(owner);
        String args = "(" + "Ljava/util/concurrent/Executor;".repeat(2) + FUTURE;
        String returnType = ")L" + result + ";";
        String descriptor = args + "Ljava/util/List;" + returnType;
        if (split) expect(type.interfaces.contains(c.names.type(manager)), manager);
        Contracts.Member create;
        if (split && c.declares(manager, "createQueuedReload", args + returnType)) {
            String client = "net/minecraft/client/Minecraft";
            var init = c.method(client, "init", ACC_PRIVATE, "()V");
            c.calls(client, c.method(client, "run", ACC_PUBLIC, "()V"), client, init);
            var queued = c.method(manager, "createQueuedReload", ACC_PUBLIC | ACC_ABSTRACT, args + returnType);
            c.calls(client, init, manager, queued);
            create = c.implementation(owner, manager, "createQueuedReload", ACC_PUBLIC, args + returnType);
        } else if (split) {
            String factory = c.declares(manager, "createFullReload", descriptor) ? "createFullReload" : "createReload";
            create = c.implementation(owner, manager, factory, ACC_PUBLIC, descriptor);
        } else {
            create = c.method(owner, "createReload", ACC_PUBLIC, descriptor);
        }
        var done = c.method(result, "done", ACC_PUBLIC | ACC_ABSTRACT, "()" + FUTURE);
        var code = method(type, create).instructions;
        code.insert(helper("Preparation", "start", "()V"));
        int returns = 0;
        for (var node : code.toArray()) if (node.getOpcode() == ARETURN) {
            code.insertBefore(node, new InsnNode(DUP));
            code.insertBefore(node, new MethodInsnNode(INVOKEINTERFACE, c.names.type(result), done.name(), done.descriptor(), true));
            code.insertBefore(node, helper("Preparation", "finishWith", "(" + FUTURE + ")V"));
            returns++;
        }
        expect(returns > 0, owner);
        return "first_reload";
    }

    static String paths(Contracts c) {
        String owner = PACK + "PathPackResources", supplier = BASE + "IoSupplier";
        var type = c.replace(owner);
        c.method(supplier, "create", ACC_PUBLIC | ACC_STATIC, "(Ljava/nio/file/Path;)L" + supplier + ";");
        int find = 0, track = 0;
        for (var method : type.methods) {
            var code = method.instructions;
            for (var node : code.toArray()) {
                if (!(node instanceof MethodInsnNode call) || call.getOpcode() != INVOKESTATIC) continue;
                if (call.owner.equals("java/nio/file/Files") && call.name.equals("find")) {
                    code.insertBefore(call, new LdcInsnNode(Type.getObjectType(type.name)));
                    code.set(call, helper("PackIndex", "find", call.desc.replace(")", "Ljava/lang/Class;)")));
                    find++;
                } else if (call.owner.equals(c.names.type(supplier)) && (method.access & ACC_SYNTHETIC) != 0
                        && call.desc.equals("(Ljava/nio/file/Path;)L" + call.owner + ";")) {
                    code.insertBefore(call, new InsnNode(DUP));
                    var hook = new InsnList();
                    hook.add(new InsnNode(DUP_X1));
                    hook.add(new InsnNode(SWAP));
                    hook.add(helper("PackIndex", "track", "(Ljava/lang/Object;Ljava/nio/file/Path;)V"));
                    code.insert(call, hook);
                    track++;
                }
            }
        }
        expect(find == 1 && track == 1, owner);
        return "builtin_zipfs";
    }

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
    static String models(Contracts c) {
        String modern = "net/minecraft/client/resources/model/cuboid/CuboidModel";
        String owner = c.inputs.definition(c.names.type(modern)) != null ? modern
            : "net/minecraft/client/renderer/block/model/BlockModel";
        String gson = "net/minecraft/util/GsonHelper";
        String desc = "(Lcom/google/gson/Gson;Ljava/io/Reader;Ljava/lang/Class;)Ljava/lang/Object;";
        var type = c.replace(owner);
        var parse = c.method(owner, "fromStream", ACC_PUBLIC | ACC_STATIC, "(Ljava/io/Reader;)L" + owner + ";");
        var read = c.method(gson, "fromJson", ACC_PUBLIC | ACC_STATIC, desc);
        c.calls(owner, parse, gson, read);
        var code = method(type, parse).instructions;
        for (var node : code) {
            if (node instanceof MethodInsnNode call && call.owner.equals(c.names.type(gson))
                    && call.name.equals(read.name()) && call.desc.equals(desc)) {
                code.insertBefore(call, new LdcInsnNode(new Handle(H_INVOKESTATIC, call.owner, call.name, desc, false)));
                code.set(call, helper("ModelRecipe", "read", desc.replace(")", HANDLE + ")")));
                return "builtin_model_tree";
            }
        }
        throw new Contracts.Refused(Contracts.Reason.BEHAVIOR, owner);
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
