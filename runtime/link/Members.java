package axial.link;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/** Build the complete replacement before publishing any change to the live owner. */
final class Members {
    private static final int VISIBILITY = ACC_PUBLIC | ACC_PRIVATE | ACC_PROTECTED;

    private static int visibility(int access) {
        switch (access & VISIBILITY) {
            case ACC_PRIVATE: return 0;
            case 0: return 1;
            case ACC_PROTECTED: return 2;
            case ACC_PUBLIC: return 3;
            default: throw new IllegalArgumentException("Invalid visibility");
        }
    }

    private static boolean compatible(int old, int live) {
        return ((old ^ live) & ~(VISIBILITY | ACC_FINAL)) == 0
            && (live & ACC_FINAL) <= (old & ACC_FINAL) && visibility(live) >= visibility(old);
    }

    private static Map<String, MethodNode> methods(ClassNode node) {
        Map<String, MethodNode> index = new HashMap<>();
        for (MethodNode m : node.methods)
            if (index.put(m.name + m.desc, m) != null) throw new IllegalArgumentException("Duplicate method");
        return index;
    }

    // Re-encode against a fresh constant pool. Frame expansion, source positions and
    // local variable names can differ between the compiler and either loader.
    private static byte[] body(MethodNode method) {
        ClassWriter writer = new ClassWriter(0);
        writer.visit(V17, ACC_PUBLIC, "Owner", null, "java/lang/Object", null);
        MethodVisitor code = writer.visitMethod(0, method.name, method.desc, null, null);
        method.accept(new MethodVisitor(ASM9, code) {
            @Override public void visitParameter(String name, int access) {}
            @Override public void visitFrame(int type, int n, Object[] locals, int size, Object[] stack) {}
            @Override public void visitLineNumber(int line, Label start) {}
            @Override public void visitLocalVariable(String name, String desc, String signature, Label a, Label b, int i) {}
            @Override public void visitMaxs(int max, int locals) { super.visitMaxs(0, 0); }
        });
        return writer.toByteArray();
    }

    private static void handle(Object value, String owner, Set<String> names) {
        if (value instanceof Handle) {
            Handle h = (Handle) value;
            if (owner.equals(h.getOwner())) names.add(h.getName() + h.getDesc());
        }
    }

    private static void dependencies(MethodNode method, String owner, Set<String> names) {
        for (AbstractInsnNode instruction : method.instructions) {
            if (instruction instanceof MethodInsnNode) {
                MethodInsnNode call = (MethodInsnNode) instruction;
                if (call.owner.equals(owner)) names.add(call.name + call.desc);
            } else if (instruction instanceof LdcInsnNode)
                handle(((LdcInsnNode) instruction).cst, owner, names);
            else if (instruction instanceof InvokeDynamicInsnNode)
                for (Object arg : ((InvokeDynamicInsnNode) instruction).bsmArgs) handle(arg, owner, names);
        }
    }

    static String merge(ClassNode live, ClassNode source, ClassNode compiled) {
        if (!live.name.equals(source.name) || !live.name.equals(compiled.name)
                || live.version != source.version || live.version != compiled.version
                || !Objects.equals(live.superName, source.superName) || !live.interfaces.containsAll(source.interfaces)
                || !compatible(source.access, live.access)) return "class-layout";
        Map<String, FieldNode> fields = new HashMap<>();
        for (FieldNode field : live.fields) if (fields.put(field.name, field) != null) return "ambiguous-field";
        for (FieldNode field : source.fields) {
            FieldNode current = fields.get(field.name);
            if (current == null || !current.desc.equals(field.desc) || !compatible(field.access, current.access)
                    || !Objects.equals(current.value, field.value)) return "field:" + field.name;
        }
        List<FieldNode> mergedFields = new ArrayList<>(live.fields);
        for (FieldNode field : compiled.fields) {
            if (source.fields.stream().anyMatch(f -> f.name.equals(field.name))) continue;
            if (fields.containsKey(field.name) || !field.name.startsWith("axial$")
                    || (field.access & (ACC_PRIVATE | ACC_SYNTHETIC)) != (ACC_PRIVATE | ACC_SYNTHETIC))
                return "new-field:" + field.name;
            mergedFields.add(field);
        }
        Map<String, MethodNode> original = methods(source);
        Map<String, MethodNode> current = methods(live);
        Map<MethodNode, MethodNode> replacements = new IdentityHashMap<>();
        List<MethodNode> additions = new ArrayList<>();
        Set<String> required = new HashSet<>();
        for (MethodNode candidate : compiled.methods) {
            String key = candidate.name + candidate.desc;
            MethodNode prior = original.get(key);
            MethodNode active = current.get(key);
            if (prior == null) {
                if (active != null || (candidate.access & ACC_PRIVATE) == 0) return "new-method:" + candidate.name;
                additions.add(candidate);
            } else {
                if (Arrays.equals(body(prior), body(candidate))) continue;
                if (active == null || !compatible(prior.access, active.access)) return "method-layout:" + prior.name;
                required.add(key);
                replacements.put(active, candidate);
            }
            dependencies(candidate, live.name, required);
        }
        Deque<String> pending = new ArrayDeque<>(required);
        while (!pending.isEmpty()) {
            String key = pending.remove();
            MethodNode prior = original.get(key);
            if (prior == null) continue;
            MethodNode active = current.get(key);
            if (active == null || !compatible(prior.access, active.access) || !Arrays.equals(body(prior), body(active))) return "modified-method:" + prior.name;
            Set<String> helpers = new HashSet<>();
            dependencies(prior, live.name, helpers);
            for (String helper : helpers) if (required.add(helper)) pending.add(helper);
        }
        // Keep live access flags, annotations and loader-specific method nodes.
        List<MethodNode> methods = new ArrayList<>(live.methods);
        methods.addAll(additions);
        replacements.forEach((active, candidate) -> {
            active.instructions = candidate.instructions;
            active.tryCatchBlocks = candidate.tryCatchBlocks;
            active.localVariables = candidate.localVariables;
            active.visibleLocalVariableAnnotations = candidate.visibleLocalVariableAnnotations;
            active.invisibleLocalVariableAnnotations = candidate.invisibleLocalVariableAnnotations;
            active.maxStack = candidate.maxStack;
            active.maxLocals = candidate.maxLocals;
        });
        live.fields = mergedFields;
        live.methods = methods;
        return null;
    }
}
