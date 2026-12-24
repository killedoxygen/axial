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

    private static void dependencies(Iterable<AbstractInsnNode> code, String owner, Set<String> names) {
        for (AbstractInsnNode instruction : code) {
            if (instruction instanceof MethodInsnNode) {
                MethodInsnNode call = (MethodInsnNode) instruction;
                if (call.owner.equals(owner)) names.add(call.name + call.desc);
            } else if (instruction instanceof LdcInsnNode)
                handle(((LdcInsnNode) instruction).cst, owner, names);
            else if (instruction instanceof InvokeDynamicInsnNode)
                for (Object arg : ((InvokeDynamicInsnNode) instruction).bsmArgs) handle(arg, owner, names);
        }
    }

    private static List<AbstractInsnNode> code(MethodNode method) {
        List<AbstractInsnNode> code = new ArrayList<>();
        for (AbstractInsnNode node : method.instructions) if (node.getOpcode() >= 0) code.add(node);
        return code;
    }

    /** Equal keys mean equal instructions. A branch equals nothing. */
    private static List<Object> key(AbstractInsnNode node) {
        Object op = node.getOpcode();
        if (node instanceof MethodInsnNode) {
            MethodInsnNode call = (MethodInsnNode) node;
            return Arrays.asList(op, call.owner, call.name, call.desc, call.itf);
        }
        if (node instanceof FieldInsnNode) {
            FieldInsnNode field = (FieldInsnNode) node;
            return Arrays.asList(op, field.owner, field.name, field.desc);
        }
        if (node instanceof InvokeDynamicInsnNode) {
            InvokeDynamicInsnNode call = (InvokeDynamicInsnNode) node;
            return Arrays.asList(op, call.name, call.desc, call.bsm, Arrays.asList(call.bsmArgs));
        }
        if (node instanceof MultiANewArrayInsnNode) return Arrays.asList(op, ((MultiANewArrayInsnNode) node).desc, ((MultiANewArrayInsnNode) node).dims);
        if (node instanceof VarInsnNode) return Arrays.asList(op, ((VarInsnNode) node).var);
        if (node instanceof IntInsnNode) return Arrays.asList(op, ((IntInsnNode) node).operand);
        if (node instanceof TypeInsnNode) return Arrays.asList(op, ((TypeInsnNode) node).desc);
        if (node instanceof LdcInsnNode) return Arrays.asList(op, ((LdcInsnNode) node).cst);
        return node instanceof InsnNode ? Collections.singletonList(op) : Arrays.asList(op, node);
    }

    /** Where the same straight-line code occurs. No jump or handler range can start or end inside it. */
    private static List<Integer> occurrences(MethodNode method, List<List<Object>> wanted) {
        Set<LabelNode> joints = new HashSet<>();
        for (AbstractInsnNode node : method.instructions) {
            if (node instanceof JumpInsnNode) joints.add(((JumpInsnNode) node).label);
            if (node instanceof TableSwitchInsnNode) {
                joints.addAll(((TableSwitchInsnNode) node).labels);
                joints.add(((TableSwitchInsnNode) node).dflt);
            }
            if (node instanceof LookupSwitchInsnNode) {
                joints.addAll(((LookupSwitchInsnNode) node).labels);
                joints.add(((LookupSwitchInsnNode) node).dflt);
            }
        }
        for (TryCatchBlockNode block : method.tryCatchBlocks) joints.addAll(Arrays.asList(block.start, block.end, block.handler));
        List<List<Object>> keys = new ArrayList<>();
        BitSet joined = new BitSet();
        for (AbstractInsnNode node : method.instructions) {
            if (node.getOpcode() >= 0) keys.add(key(node));
            else if (node instanceof LabelNode && joints.contains(node)) joined.set(keys.size());
        }
        List<Integer> found = new ArrayList<>();
        for (int at = 0; at + wanted.size() <= keys.size(); at++) {
            int joint = joined.nextSetBit(at + 1);
            if ((joint < 0 || joint >= at + wanted.size()) && keys.subList(at, at + wanted.size()).equals(wanted)) found.add(at);
        }
        return found;
    }

    private static int variable(AbstractInsnNode node) {
        return node instanceof VarInsnNode ? ((VarInsnNode) node).var : node instanceof IincInsnNode ? ((IincInsnNode) node).var : -1;
    }

    private static long writes(MethodNode method, int variable) {
        return code(method).stream().filter(node -> variable(node) == variable
            && (node instanceof IincInsnNode || node.getOpcode() >= ISTORE)).count();
    }

    /**
     * Repeat compiled changes in a method that a mod changed elsewhere. Each change needs the exact code of its
     * operands and call, as often as before, and no new write to a variable that this code reads. Only the code
     * that a change adds needs what it calls here intact: what it repeats already runs in the live method.
     */
    private static MethodNode move(MethodNode source, MethodNode live, MethodNode compiled, int[][] spans, List<AbstractInsnNode> moved) {
        MethodNode result = new MethodNode(ASM9, live.access, live.name, live.desc, null, null);
        live.accept(result);
        List<AbstractInsnNode> before = code(source), after = code(result), edited = code(compiled);
        int shift = 0;
        for (int[] span : spans) {
            int from = span[0], size = span[1] - from, at = 0;
            List<AbstractInsnNode> replaced = before.subList(from, from + size);
            List<AbstractInsnNode> added = edited.subList(from + shift, from + shift + span[2]);
            shift += span[2] - size;
            if (size > 0) {
                List<List<Object>> wanted = new ArrayList<>();
                for (AbstractInsnNode node : replaced) wanted.add(key(node));
                List<Integer> known = occurrences(source, wanted), found = occurrences(live, wanted);
                if (!known.contains(from) || known.size() != found.size()) return null;
                at = found.get(known.indexOf(from));
            }
            for (List<AbstractInsnNode> code : Arrays.asList(replaced, added))
                for (AbstractInsnNode node : code)
                    if (variable(node) >= 0 && writes(source, variable(node)) != writes(live, variable(node))) return null;
            for (AbstractInsnNode node : added) result.instructions.insertBefore(after.get(at), node.clone(Collections.emptyMap()));
            for (AbstractInsnNode node : after.subList(at, at + size)) result.instructions.remove(node);
            List<List<Object>> repeated = new ArrayList<>();
            for (AbstractInsnNode node : replaced) repeated.add(key(node));
            for (AbstractInsnNode node : added) if (!repeated.remove(key(node))) moved.add(node);
        }
        result.maxStack += compiled.maxStack;
        return result;
    }

    private static long reads(Collection<MethodNode> methods, String owner, FieldNode field) {
        List<Object> read = Arrays.asList((field.access & ACC_STATIC) != 0 ? GETSTATIC : GETFIELD, owner, field.name, field.desc);
        return methods.stream().flatMap(method -> code(method).stream()).filter(node -> node instanceof FieldInsnNode && key(node).equals(read)).count();
    }

    /**
     * An edit can take over every read of a field. A mod that reads it as well, or lets other classes do so, would then
     * see a value that nobody keeps.
     */
    private static boolean abandoned(FieldNode field, FieldNode current, ClassNode live, ClassNode source, ClassNode compiled, Set<String> original) {
        long before = reads(source.methods, source.name, field);
        List<MethodNode> after = new ArrayList<>(compiled.methods);
        after.removeIf(method -> !original.contains(method.name + method.desc));
        return before > 0 && reads(after, source.name, field) == 0
            && (reads(live.methods, source.name, field) != before || visibility(current.access) > visibility(field.access));
    }

    /** Movable changes only need their own code intact. Any other change needs its whole method and everything it calls here. */
    static String merge(ClassNode live, ClassNode source, ClassNode compiled, Map<String, int[][]> movable) {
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
        for (FieldNode field : source.fields)
            if (abandoned(field, fields.get(field.name), live, source, compiled, original.keySet())) return "used-field:" + field.name;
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
                int[][] spans = movable.get(key);
                if (spans != null) {
                    List<AbstractInsnNode> moved = new ArrayList<>();
                    MethodNode replacement = move(prior, active, candidate, spans, moved);
                    if (replacement == null) return "modified-call:" + prior.name;
                    replacements.put(active, replacement);
                    dependencies(moved, live.name, required);
                    continue;
                }
                required.add(key);
                replacements.put(active, candidate);
            }
            dependencies(candidate.instructions, live.name, required);
        }
        Deque<String> pending = new ArrayDeque<>(required);
        while (!pending.isEmpty()) {
            String key = pending.remove();
            MethodNode prior = original.get(key);
            if (prior == null) continue;
            MethodNode active = current.get(key);
            if (active == null || !compatible(prior.access, active.access) || !Arrays.equals(body(prior), body(active))) return "modified-method:" + prior.name;
            Set<String> helpers = new HashSet<>();
            dependencies(prior.instructions, live.name, helpers);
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
