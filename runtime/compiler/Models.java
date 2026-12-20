package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Resources.*;
import static org.objectweb.asm.Opcodes.*;

/** Only shared unbaked roots are coalesced. The bakery still sees every state. */
final class Models {
    private static final String BASE = "net/minecraft/client/resources/model/";
    private static final String BLOCK = "net/minecraft/client/renderer/block/model/";

    static String roots(Contracts c) {
        boolean modern = c.inputs.definition(c.names.type(BASE + "ModelDiscovery")) != null;
        var owner = c.replace(BASE + (modern ? "ModelManager" : "ModelBakery"));
        String simple = modern ? "net/minecraft/client/renderer/block/dispatch/BlockStateModel$SimpleCachedUnbakedRoot" : BLOCK + "MultiVariant";
        String multi = modern ? "net/minecraft/client/renderer/block/dispatch/multipart/MultiPartModel$Unbaked" : BLOCK + "multipart/MultiPart";
        int matches = 0;
        for (var method : owner.methods) {
            if (!method.name.equals(modern ? "discoverModelDependencies" : "<init>")) continue;
            for (var node : method.instructions.toArray()) {
                if (!(node instanceof MethodInsnNode call) || !call.owner.equals("java/util/Collection")
                        || !call.name.equals("forEach") || !call.desc.equals("(Ljava/util/function/Consumer;)V")) continue;
                expect(call.getPrevious() instanceof InvokeDynamicInsnNode action && action.name.equals("accept"), owner.name);
                if (matches++ > 0) continue;
                for (String root : List.of(simple, multi))
                    method.instructions.insertBefore(call, new LdcInsnNode(Type.getObjectType(c.type(root).name)));
                method.instructions.set(call, helper("Models", "roots",
                    "(Ljava/util/Collection;Ljava/util/function/Consumer;Ljava/lang/Class;Ljava/lang/Class;)V"));
            }
        }
        expect(matches == (modern ? 2 : 1), owner.name);
        return modern ? "discovery" : "bakery";
    }

    static String parents(Contracts c) {
        String owner = BASE + "ModelDiscovery", wrapper = owner + "$ModelWrapper";
        var type = c.replace(owner);
        var validate = c.method(owner, "propagateValidity", ACC_PRIVATE | ACC_STATIC, "(Ljava/util/List;)V");
        for (String field : List.of("parent", "valid")) {
            var match = c.type(wrapper).fields.stream().filter(f -> f.name.equals(field)).findFirst()
                .orElseThrow(() -> new Contracts.Refused(Contracts.Reason.MISSING_MEMBER, field));
            c.reads(owner, validate, wrapper, c.field(wrapper, field, match.access, field.equals("valid") ? "Z" : "L" + wrapper + ";"));
        }
        Template.bind(type, method(type, validate), "Parents", Map.of("Model", wrapper));
        return "ordered_paths";
    }

    static String faces(Contracts c) {
        String multimap = "com/google/common/collect/Multimap", faces = "axial/runtime/Models$Faces";
        var type = c.replace(BASE + "geometry/QuadCollection$Builder");
        var fields = type.fields.stream().filter(f -> f.desc.equals("L" + multimap + ";")).toList();
        expect(fields.size() == 1 && (fields.get(0).access & ACC_PRIVATE) != 0, type.name);
        var field = fields.get(0);
        field.desc = "L" + faces + ";";
        field.signature = null;
        int constructors = 0;
        for (var method : type.methods) {
            for (var node : method.instructions.toArray()) {
                if (node instanceof FieldInsnNode load && load.owner.equals(type.name) && load.name.equals(field.name))
                    load.desc = field.desc;
                if (!(node instanceof MethodInsnNode call)) continue;
                if (call.owner.equals("com/google/common/collect/ArrayListMultimap") && call.name.equals("create")) {
                    expect(call.desc.equals("()Lcom/google/common/collect/ArrayListMultimap;"), type.name);
                    method.instructions.set(call, helper("Models$Faces", "create", "()L" + faces + ";"));
                    constructors++;
                } else if (call.owner.equals(multimap)) {
                    expect(Set.of("get(Ljava/lang/Object;)Ljava/util/Collection;", "isEmpty()Z",
                        "put(Ljava/lang/Object;Ljava/lang/Object;)Z", "putAll(Ljava/lang/Object;Ljava/lang/Iterable;)Z")
                        .contains(call.name + call.desc), type.name);
                    method.instructions.set(call, new MethodInsnNode(INVOKEVIRTUAL, faces, call.name, call.desc, false));
                }
            }
        }
        expect(constructors == 1, type.name);
        return "direction_buckets";
    }
    static String multipart(Contracts c) {
        String base = BLOCK + "multipart/", owner = base + "Selector", condition = base + "Condition";
        String rule = "axial/runtime/Models$Test";
        String desc = "(Lnet/minecraft/world/level/block/state/StateDefinition;)Ljava/util/function/Predicate;";
        var type = c.replace(owner);
        var init = method(type, c.method(owner, "<init>", ACC_PUBLIC, "(L" + condition + ";L" + BLOCK + "MultiVariant;)V"));
        var get = c.method(owner, "getPredicate", ACC_PUBLIC, desc);
        c.calls(owner, get, condition, c.method(condition, "getPredicate", ACC_PUBLIC | ACC_ABSTRACT, desc));
        var code = method(type, get).instructions;
        var invoke = code.getLast().getPrevious();
        expect(invoke instanceof MethodInsnNode && invoke.getOpcode() == INVOKEINTERFACE
            && type.fields.stream().noneMatch(f -> f.name.equals("axial$test")), owner);
        var call = (MethodInsnNode) invoke;
        type.fields.add(new FieldNode(ACC_PRIVATE | ACC_FINAL | ACC_SYNTHETIC, "axial$test", "L" + rule + ";", null, null));
        var initialize = new InsnList();
        initialize.add(new VarInsnNode(ALOAD, 0));
        initialize.add(new TypeInsnNode(NEW, rule));
        initialize.add(new InsnNode(DUP));
        initialize.add(new MethodInsnNode(INVOKESPECIAL, rule, "<init>", "()V", false));
        initialize.add(new FieldInsnNode(PUTFIELD, type.name, "axial$test", "L" + rule + ";"));
        expect(init.instructions.getLast().getOpcode() == RETURN, owner);
        init.instructions.insertBefore(init.instructions.getLast(), initialize);
        code.insert(new FieldInsnNode(GETFIELD, type.name, "axial$test", "L" + rule + ";"));
        code.insert(new VarInsnNode(ALOAD, 0));
        code.insertBefore(call, new LdcInsnNode(Type.getObjectType(c.type(base + "KeyValueCondition").name)));
        code.insertBefore(call, new LdcInsnNode(new Handle(H_INVOKEINTERFACE, call.owner, call.name, call.desc, true)));
        code.set(call, new MethodInsnNode(INVOKEVIRTUAL, rule, "compile",
            "(Ljava/lang/Object;Ljava/lang/Object;Ljava/lang/Class;" + HANDLE + ")Ljava/util/function/Predicate;", false));
        return "property_test";
    }
}
