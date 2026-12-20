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
