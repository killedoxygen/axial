package axial.link;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/** Build the complete replacement before publishing any change to the live owner. */
final class Members {
    private static final int VISIBILITY = ACC_PUBLIC | ACC_PRIVATE | ACC_PROTECTED;

    private static int visibility(int access) {
        return switch (access & VISIBILITY) {
            case ACC_PRIVATE -> 0;
            case 0 -> 1;
            case ACC_PROTECTED -> 2;
            case ACC_PUBLIC -> 3;
            default -> throw new IllegalArgumentException("Invalid visibility");
        };
    }

    private static boolean compatible(int old, int live) {
        return ((old ^ live) & ~(VISIBILITY | ACC_FINAL)) == 0
            && (live & ACC_FINAL) <= (old & ACC_FINAL) && visibility(live) >= visibility(old);
    }

    private static Map<String, MethodNode> methods(ClassNode node) {
        var index = new HashMap<String, MethodNode>();
        for (var m : node.methods)
            if (index.put(m.name + m.desc, m) != null) throw new IllegalArgumentException("Duplicate method");
        return index;
    }

    // Re-encode against a fresh constant pool. Frame expansion, source positions and
    // local variable names can differ between the compiler and either loader.
    private static byte[] body(MethodNode method) {
        var writer = new ClassWriter(0);
        writer.visit(V17, ACC_PUBLIC, "Owner", null, "java/lang/Object", null);
        var code = writer.visitMethod(0, method.name, method.desc, null, null);
        method.accept(new MethodVisitor(ASM9, code) {
            @Override public void visitParameter(String name, int access) {}
            @Override public void visitFrame(int type, int n, Object[] locals, int size, Object[] stack) {}
            @Override public void visitLineNumber(int line, Label start) {}
            @Override public void visitLocalVariable(String name, String desc, String signature, Label a, Label b, int i) {}
            @Override public void visitMaxs(int max, int locals) { super.visitMaxs(0, 0); }
        });
        return writer.toByteArray();
    }

    private static void dependencies(MethodNode method, String owner, Set<String> names) {
        for (var instruction : method.instructions) {
            if (instruction instanceof MethodInsnNode call && call.owner.equals(owner))
                names.add(call.name + call.desc);
            if (instruction instanceof LdcInsnNode constant && constant.cst instanceof Handle h && owner.equals(h.getOwner()))
                names.add(h.getName() + h.getDesc());
            if (instruction instanceof InvokeDynamicInsnNode dynamic)
                for (Object arg : dynamic.bsmArgs)
                    if (arg instanceof Handle h && owner.equals(h.getOwner())) names.add(h.getName() + h.getDesc());
        }
    }

    static String merge(ClassNode live, ClassNode source, ClassNode compiled) {
        if (!live.name.equals(source.name) || !live.name.equals(compiled.name)
                || live.version != source.version || live.version != compiled.version
                || !Objects.equals(live.superName, source.superName) || !live.interfaces.containsAll(source.interfaces)
                || !compatible(source.access, live.access)) return "class-layout";
        var fields = new HashMap<String, FieldNode>();
        for (var field : live.fields) if (fields.put(field.name, field) != null) return "ambiguous-field";
        for (var field : source.fields) {
            var current = fields.get(field.name);
            if (current == null || !current.desc.equals(field.desc) || !compatible(field.access, current.access)
                    || !Objects.equals(current.value, field.value)) return "field:" + field.name;
        }
        var mergedFields = new ArrayList<>(live.fields);
        for (var field : compiled.fields) {
            if (source.fields.stream().anyMatch(f -> f.name.equals(field.name))) continue;
            if (fields.containsKey(field.name) || !field.name.startsWith("axial$")
                    || (field.access & (ACC_PRIVATE | ACC_SYNTHETIC)) != (ACC_PRIVATE | ACC_SYNTHETIC))
                return "new-field:" + field.name;
            mergedFields.add(field);
        }
        var original = methods(source);
        var current = methods(live);
        var replacements = new IdentityHashMap<MethodNode, MethodNode>();
        var additions = new ArrayList<MethodNode>();
        var required = new HashSet<String>();
        for (var candidate : compiled.methods) {
            String key = candidate.name + candidate.desc;
            var prior = original.get(key);
            var active = current.get(key);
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
        var pending = new ArrayDeque<>(required);
        while (!pending.isEmpty()) {
            String key = pending.remove();
            var prior = original.get(key);
            if (prior == null) continue;
            var active = current.get(key);
            if (active == null || !compatible(prior.access, active.access) || !Arrays.equals(body(prior), body(active))) return "modified-method:" + prior.name;
            var helpers = new HashSet<String>();
            dependencies(prior, live.name, helpers);
            for (String helper : helpers) if (required.add(helper)) pending.add(helper);
        }
        // Keep live access flags, annotations and loader-specific method nodes.
        var methods = new ArrayList<>(live.methods);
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
