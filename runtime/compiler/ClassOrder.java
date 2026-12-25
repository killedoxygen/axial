package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/**
 * Classes in the order that a depth-first walk from an entry point meets them. This guides definition
 * ahead of use and may guess. Its reader never runs an initializer.
 */
final class ClassOrder {
    private record Declaration(String parent, String[] interfaces, boolean isInterface, Map<String, List<Step>> code, Set<String> unset) {}
    /**
     * A step with a member calls it, or every method of a lambda. A step without one starts or only names a class. One
     * with a target goes there while nothing sets the switch that it names.
     */
    private record Step(String type, String member, boolean starts, int target) {}
    private static final class Position {
        final List<Step> code;
        int next;

        Position(List<Step> code) { this.code = code; }
    }

    private static final String INITIALIZER = "<clinit>()V", LAMBDA = "lambda";
    private static final Set<String> MODS = Set.of("net/fabricmc/api/ModInitializer", "net/fabricmc/api/ClientModInitializer",
        "Lnet/minecraftforge/fml/common/Mod;", "Lnet/minecraftforge/fml/common/Mod$EventBusSubscriber;",
        "Lnet/neoforged/fml/common/Mod;", "Lnet/neoforged/fml/common/EventBusSubscriber;", "Lnet/neoforged/fml/common/Mod$EventBusSubscriber;");
    private final Inputs inputs;
    private final Map<String, Declaration> declarations = new HashMap<>();
    private final Set<String> defined = new LinkedHashSet<>(), started = new HashSet<>();
    private final Set<List<Step>> entered = Collections.newSetFromMap(new IdentityHashMap<>());
    private final Deque<Position> pending = new ArrayDeque<>();

    ClassOrder(Inputs inputs) { this.inputs = inputs; }

    static List<String> from(Inputs inputs, String owner, String method) { return new ClassOrder(inputs).from(owner, method); }

    /** What this entry point needs and no earlier one did. */
    List<String> from(String owner, String method) {
        int known = defined.size();
        call(owner, method);
        start(owner);
        return walk(known);
    }

    /** What the mods need when the loader starts them. */
    List<String> mods() {
        int known = defined.size();
        for (String name : inputs.types()) {
            var type = new ClassNode();
            new ClassReader(inputs.definition(name).bytes()).accept(type, ClassReader.SKIP_CODE);
            if (Collections.disjoint(type.interfaces, MODS) && (type.visibleAnnotations == null || type.visibleAnnotations.stream().noneMatch(own -> MODS.contains(own.desc)))) continue;
            declaration(name).code.forEach((method, code) -> { if (!method.startsWith("lambda$")) enter(code); });
            start(name);
            walk(known);
        }
        return walk(known);
    }

    private List<String> walk(int known) {
        while (!pending.isEmpty()) {
            var at = pending.peek();
            if (at.next == at.code.size()) {
                pending.pop();
                continue;
            }
            var step = at.code.get(at.next++);
            if (step.target > 0) {
                var owner = declaration(step.type);
                if (owner != null && owner.unset.contains(step.member)) at.next = step.target;
                continue;
            }
            if (step.starts) start(step.type);
            else define(step.type);
            if (LAMBDA.equals(step.member)) {
                if (declaration(step.type) != null) declaration(step.type).code.forEach((method, code) -> { if (!method.startsWith("<") && !method.startsWith("create(")) enter(code); });
            } else if (step.member != null) call(step.type, step.member);
        }
        return defined.stream().skip(known).toList();
    }

    private void define(String type) {
        String name = type.startsWith("[") ? type.substring(type.lastIndexOf('[') + 1).replaceAll("^L|;$", "") : type;
        if (defined.contains(name)) return;
        var declaration = declaration(name);
        if (declaration == null) return;
        if (declaration.parent != null) define(declaration.parent);
        for (String api : declaration.interfaces) define(api);
        defined.add(name);
    }

    private void start(String type) {
        define(type);
        var declaration = declaration(type);
        if (declaration == null || !started.add(type)) return;
        enter(declaration.code.get(INITIALIZER));
        if (!declaration.isInterface && declaration.parent != null) start(declaration.parent);
    }

    private void call(String owner, String member) {
        for (var declaration = declaration(owner); declaration != null; ) {
            var code = declaration.code.get(member);
            if (code != null) {
                enter(code);
                return;
            }
            Declaration inherited = null;
            for (String api : declaration.interfaces)
                if (declaration(api) != null && declaration(api).code.containsKey(member)) inherited = declaration(api);
            declaration = inherited != null ? inherited : declaration.parent == null ? null : declaration(declaration.parent);
        }
    }

    private void enter(List<Step> code) {
        if (code != null && entered.add(code)) pending.push(new Position(code));
    }

    private Declaration declaration(String name) {
        if (declarations.containsKey(name)) return declarations.get(name);
        var definition = inputs.definition(name);
        var found = definition == null ? null : read(new ClassReader(definition.bytes()));
        declarations.put(name, found);
        return found;
    }

    private static Declaration read(ClassReader reader) {
        var type = new ClassNode();
        reader.accept(type, ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
        var code = new LinkedHashMap<String, List<Step>>();
        var unset = new HashSet<String>();
        for (var field : type.fields) if ((field.access & ACC_STATIC) != 0 && field.desc.equals("Z") && field.value == null) unset.add(field.name);
        for (var method : type.methods) {
            if ((method.access & ACC_ABSTRACT) != 0) continue;
            for (var node : method.instructions) if (node instanceof FieldInsnNode field && field.getOpcode() == PUTSTATIC) unset.remove(field.name);
            code.put(method.name + method.desc, steps(type.name, method));
        }
        return new Declaration(type.superName, type.interfaces.toArray(String[]::new), (type.access & ACC_INTERFACE) != 0, code, unset);
    }

    private static boolean isLambda(String owner) { return Character.isDigit(owner.charAt(owner.lastIndexOf('$') + 1)) && owner.contains("$axial$"); }

    private static void hand(List<Step> steps, Handle body) {
        if (body.getDesc().startsWith("(")) steps.add(new Step(body.getOwner(), body.getName() + body.getDesc(), body.getTag() == H_INVOKESTATIC || body.getTag() == H_NEWINVOKESPECIAL, 0));
    }

    private static List<Step> steps(String own, MethodNode method) {
        var steps = new ArrayList<Step>();
        var labels = new HashMap<AbstractInsnNode, Integer>();
        var switches = new HashMap<Integer, LabelNode>();
        // Only what runs once for all shows which lambdas run soon.
        boolean eager = (method.access & ACC_STATIC) != 0;
        for (var node : method.instructions) {
            int op = node.getOpcode();
            if (node instanceof LabelNode) labels.put(node, steps.size());
            else if (node instanceof TypeInsnNode named) steps.add(new Step(named.desc, null, op == NEW, 0));
            else if (node instanceof FieldInsnNode field && (op == GETSTATIC || op == PUTSTATIC)) {
                steps.add(new Step(field.owner, eager && isLambda(field.owner) ? LAMBDA : null, true, 0));
                if (op == GETSTATIC && field.desc.equals("Z") && node.getNext() instanceof JumpInsnNode jump && jump.getOpcode() == IFEQ) {
                    switches.put(steps.size(), jump.label);
                    steps.add(new Step(field.owner, field.name, false, 0));
                }
            } else if (node instanceof MethodInsnNode call) {
                steps.add(new Step(call.owner, !isLambda(call.owner) ? call.name + call.desc : eager ? LAMBDA : null, op == INVOKESTATIC, 0));
            } else if (node instanceof InvokeDynamicInsnNode site) {
                steps.add(new Step(Type.getReturnType(site.desc).getInternalName(), null, false, 0));
                for (Object argument : site.bsmArgs) if (argument instanceof Handle body) hand(steps, body);
            } else if (node instanceof LdcInsnNode constant) {
                if (constant.cst instanceof Type named && named.getSort() == Type.OBJECT) steps.add(new Step(named.getInternalName(), null, false, 0));
                // A helper runs what an edit hands to it.
                else if (constant.cst instanceof Handle body) hand(steps, body);
                else if (constant.cst instanceof String name && name.startsWith("axial$")) steps.add(new Step(own, name + "()V", false, 0));
            }
        }
        switches.forEach((at, label) -> steps.set(at, new Step(steps.get(at).type, steps.get(at).member, false, Math.max(labels.get(label), at + 1))));
        return steps;
    }
}
