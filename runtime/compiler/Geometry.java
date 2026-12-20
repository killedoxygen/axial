package axial;

import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Resources.*;
import static org.objectweb.asm.Opcodes.*;

/** Only share the pure shape operations. Each state retains its own full cache. */
final class Geometry {
    private static final String BLOCKS = "net/minecraft/world/level/block/";
    private static final String SHAPES = "net/minecraft/world/phys/shapes/";
    private static final String SHAPE = "L" + SHAPES + "VoxelShape;";
    private static final String OBJECT = "Ljava/lang/Object;";

    static void wrap(InsnList code, MethodInsnNode call, String helper, String arguments) {
        code.insertBefore(call, new LdcInsnNode(handle(call)));
        Type result = Type.getReturnType(call.desc);
        boolean returns = result.getSort() != Type.VOID;
        if (returns) code.insert(call, new TypeInsnNode(CHECKCAST, result.getInternalName()));
        code.set(call, helper("Geometry", helper, "(" + arguments + HANDLE + ")" + (returns ? OBJECT : "V")));
    }

    private static Handle handle(MethodInsnNode call) {
        return new Handle(H_INVOKESTATIC, call.owner, call.name, call.desc, false);
    }

    // The cache already takes the enum length in <clinit>. Keep that exact
    // order for its private read-only loop instead of cloning it for each face.
    static String cache(Contracts c) {
        String owner = BLOCKS + "state/BlockBehaviour$BlockStateBase$Cache", support = BLOCKS + "SupportType";
        var type = c.replace(owner);
        var init = type.methods.stream().filter(m -> m.name.equals("<init>")).toList();
        expect(init.size() == 1, owner);
        var constructor = c.method(owner, "<init>", init.get(0).access & ACC_PRIVATE, "(L" + BLOCKS + "state/BlockState;)V");
        var values = c.method(support, "values", ACC_PUBLIC | ACC_STATIC, "()[L" + support + ";");
        var array = values.descriptor().substring(2);
        String field = "axial$support";
        expect(type.fields.stream().noneMatch(f -> f.name.equals(field)), owner);
        type.fields.add(new FieldNode(ACC_PRIVATE | ACC_STATIC | ACC_FINAL | ACC_SYNTHETIC, field, array, null, null));
        int definitions = 0, reads = 0, bounds = 0;
        for (var method : type.methods) {
            var code = method.instructions;
            for (var node : code.toArray()) {
                if (!(node instanceof MethodInsnNode call)) continue;
                if (call.owner.equals(c.names.type(support)) && call.name.equals(values.name())
                        && call.desc.equals(values.descriptor()) && call.getOpcode() == INVOKESTATIC) {
                    if (method.name.equals("<clinit>")) {
                        expect(call.getNext().getOpcode() == ARRAYLENGTH, owner);
                        code.insert(call, new FieldInsnNode(PUTSTATIC, type.name, field, array));
                        code.insert(call, new InsnNode(DUP));
                        definitions++;
                    } else {
                        expect(method == method(type, constructor) && readOnlyLoop(call.getNext()), owner);
                        code.set(call, new FieldInsnNode(GETSTATIC, type.name, field, array));
                        reads++;
                    }
                }
                if (!call.owner.equals("java/util/stream/Stream") || !call.name.equals("anyMatch")) continue;
                expect(method == method(type, constructor) && call.getOpcode() == INVOKEINTERFACE
                    && call.desc.equals("(Ljava/util/function/Predicate;)Z")
                    && call.getPrevious() instanceof InvokeDynamicInsnNode factory
                    && factory.desc.equals("(L" + type.name + ";)Ljava/util/function/Predicate;")
                    && factory.getPrevious() instanceof VarInsnNode self && self.getOpcode() == ALOAD && self.var == 0, owner);
                var stream = call.getPrevious().getPrevious().getPrevious();
                expect(stream instanceof MethodInsnNode m && m.owner.equals("java/util/Arrays") && m.name.equals("stream")
                    && m.desc.equals("([Ljava/lang/Object;)Ljava/util/stream/Stream;"), owner);
                code.remove(stream);
                code.set(call, helper("Geometry", "any", "([Ljava/lang/Object;Ljava/util/function/Predicate;)Z"));
                bounds++;
            }
        }
        expect(definitions == 1 && reads == 1 && bounds == 1, owner);
        return "shape_bounds_and_support";
    }

    private static boolean readOnlyLoop(AbstractInsnNode first) {
        if (!(first instanceof VarInsnNode array) || first.getOpcode() != ASTORE) return false;
        int lengths = 0, elements = 0;
        for (var node = first.getNext(); node != null; node = node.getNext()) {
            if (!(node instanceof VarInsnNode use) || use.var != array.var) continue;
            if (use.getOpcode() != ALOAD) return false;
            var next = use.getNext();
            if (next.getOpcode() == ARRAYLENGTH) lengths++;
            else if (next.getOpcode() == ILOAD && next.getNext().getOpcode() == AALOAD) elements++;
            else return false;
        }
        return lengths == 1 && elements == 1;
    }

    static String walls(Contracts c) {
        String wall = BLOCKS + "WallBlock", block = BLOCKS + "Block", shapes = SHAPES + "Shapes";
        var type = c.replace(wall);
        var make = c.method(wall, "makeShapes", ACC_PRIVATE,
            "(FFFFFF)Ljava/util/Map;", "(FF)Ljava/util/function/Function;");
        var factory = method(type, make);
        boolean rotated = factory.desc.startsWith("(FF)");
        int boxes = 0, turns = 0, joins = 0;
        for (var method : type.methods) {
            var code = method.instructions;
            for (var node : code.toArray()) {
                if (!(node instanceof MethodInsnNode call) || call.getOpcode() != INVOKESTATIC) continue;
                if (method == factory && matches(c, call, block, "box", "(DDDDDD)" + SHAPE)) {
                    wrap(code, call, "box", "DDDDDD");
                    boxes++;
                } else if (method == factory && rotated && matches(c, call, block, "boxZ", "(DDDDD)" + SHAPE)) {
                    wrap(code, call, "side", "DDDDD");
                    boxes++;
                } else if (method == factory && rotated && matches(c, call, block, "column", "(DDD)" + SHAPE)) {
                    wrap(code, call, "post", "DDD");
                    boxes++;
                } else if (method == factory && rotated && matches(c, call, shapes, "rotateHorizontal",
                        "(" + SHAPE + ")Ljava/util/Map;")) {
                    wrap(code, call, "rotate", OBJECT);
                    turns++;
                } else if (matches(c, call, shapes, "or", "(" + SHAPE + SHAPE + ")" + SHAPE)) {
                    wrap(code, call, "union", OBJECT + OBJECT);
                    joins++;
                }
            }
        }
        expect(rotated ? boxes == 3 && turns == 2 && joins == 1 : boxes == 9 && joins == 3, wall);
        return rotated ? "rotated_walls" : "wall_maps";
    }

    private static boolean matches(Contracts c, MethodInsnNode call, String owner, String name, String desc) {
        if (!call.owner.equals(c.names.type(owner)) || !call.desc.equals(c.names.descriptor(desc))
                || !call.name.equals(c.names.symbol(owner, name, desc).name())) return false;
        c.method(owner, name, ACC_STATIC | ACC_PUBLIC, desc);
        return true;
    }

    static String support(Contracts c, String suffix) {
        String owner = BLOCKS + "SupportType" + suffix;
        var type = c.replace(owner);
        var link = new Handle(H_INVOKESTATIC, "axial/runtime/Geometry", "support",
            "(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;"
                + HANDLE + ")Ljava/lang/invoke/CallSite;", false);
        int tests = 0;
        for (var method : type.methods) {
            for (var node : method.instructions.toArray()) {
                if (!(node instanceof MethodInsnNode call) || call.getOpcode() != INVOKESTATIC
                        || !matches(c, call, SHAPES + "Shapes", "joinIsNotEmpty",
                            "(" + SHAPE + SHAPE + "L" + SHAPES + "BooleanOp;)Z")) continue;
                method.instructions.set(call, new InvokeDynamicInsnNode("support", call.desc, link, handle(call)));
                tests++;
            }
        }
        expect(tests == 1, owner);
        return "face_support";
    }
}
