package axial;

import java.util.*;
import org.objectweb.asm.*;

import static org.objectweb.asm.Opcodes.*;

/**
 * Classes in the order that a depth-first walk from the entry point meets them. This guides definition
 * ahead of use and may guess. Its reader never runs an initializer.
 */
final class ClassOrder {
    private record Declaration(String parent, String[] interfaces, boolean isInterface, Map<String, List<Step>> code) {}
    // A step with a member calls it. A step without one starts or only names a class.
    private record Step(String type, String member, boolean starts) {}

    private static final String INITIALIZER = "<clinit>()V";
    private final Inputs inputs;
    private final Map<String, Declaration> declarations = new HashMap<>();
    private final Set<String> defined = new LinkedHashSet<>(), started = new HashSet<>();
    private final Set<List<Step>> entered = Collections.newSetFromMap(new IdentityHashMap<>());
    private final Deque<Iterator<Step>> pending = new ArrayDeque<>();

    private ClassOrder(Inputs inputs) { this.inputs = inputs; }

    static List<String> from(Inputs inputs, String owner, String method) {
        var order = new ClassOrder(inputs);
        order.call(owner, method);
        order.start(owner);
        while (!order.pending.isEmpty()) {
            var steps = order.pending.peek();
            if (!steps.hasNext()) {
                order.pending.pop();
                continue;
            }
            var step = steps.next();
            if (step.starts) order.start(step.type);
            else order.define(step.type);
            if (step.member != null) order.call(step.type, step.member);
        }
        return List.copyOf(order.defined);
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
        if (code != null && entered.add(code)) pending.push(code.iterator());
    }

    private Declaration declaration(String name) {
        if (declarations.containsKey(name)) return declarations.get(name);
        var definition = inputs.definition(name);
        var found = definition == null ? null : read(new ClassReader(definition.bytes()));
        declarations.put(name, found);
        return found;
    }

    private static Declaration read(ClassReader reader) {
        var code = new HashMap<String, List<Step>>();
        reader.accept(new ClassVisitor(ASM9) {
            @Override public MethodVisitor visitMethod(int access, String name, String desc, String signature, String[] thrown) {
                if ((access & ACC_ABSTRACT) != 0) return null;
                var steps = new ArrayList<Step>();
                code.put(name + desc, steps);
                return new MethodVisitor(ASM9) {
                    @Override public void visitTypeInsn(int op, String type) { steps.add(new Step(type, null, op == NEW)); }
                    @Override public void visitFieldInsn(int op, String owner, String field, String type) {
                        if (op == GETSTATIC || op == PUTSTATIC) steps.add(new Step(owner, null, true));
                    }
                    @Override public void visitMethodInsn(int op, String owner, String method, String type, boolean itf) {
                        steps.add(new Step(owner, method + type, op == INVOKESTATIC));
                    }
                    @Override public void visitInvokeDynamicInsn(String method, String type, Handle link, Object... arguments) {
                        steps.add(new Step(Type.getReturnType(type).getInternalName(), null, false));
                        for (Object argument : arguments) if (argument instanceof Handle body && body.getDesc().startsWith("("))
                            steps.add(new Step(body.getOwner(), body.getName() + body.getDesc(),
                                body.getTag() == H_INVOKESTATIC || body.getTag() == H_NEWINVOKESPECIAL));
                    }
                    @Override public void visitLdcInsn(Object value) {
                        if (value instanceof Type type && type.getSort() == Type.OBJECT) steps.add(new Step(type.getInternalName(), null, false));
                    }
                };
            }
        }, ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
        return new Declaration(reader.getSuperName(), reader.getInterfaces(), (reader.getAccess() & ACC_INTERFACE) != 0, code);
    }
}
