package axial;

import java.util.*;
import org.objectweb.asm.Opcodes;
import org.objectweb.asm.tree.*;
import org.objectweb.asm.tree.analysis.*;

/** Control and value flow of one method. Locals, stack copies and casts are transparent. */
final class Flow {
    /** One way in and one way out. The exit is the first instruction every path reaches afterwards. */
    record Region(AbstractInsnNode entry, AbstractInsnNode exit, Set<AbstractInsnNode> body) {}

    private final InsnList code;
    private final int size;
    private final Graph graph;
    private final Map<AbstractInsnNode, List<Set<AbstractInsnNode>>> operands = new IdentityHashMap<>();
    private final Map<AbstractInsnNode, Set<AbstractInsnNode>> uses = new IdentityHashMap<>();
    private final int[] depths;

    Flow(String owner, MethodNode method) {
        code = method.instructions;
        size = code.size();
        graph = new Graph(size);
        depths = new int[size];
        try {
            var frames = new Analyzer<>(new Values()) {
                @Override protected void newControlFlowEdge(int from, int to) { graph.edge(from, to); }
                @Override protected boolean newControlFlowExceptionEdge(int from, int to) {
                    graph.edge(from, to);
                    return true;
                }
            }.analyze(owner, method);
            for (int i = 0; i < size; i++) depths[i] = frames[i] == null ? -1 : frames[i].getStackSize();
        } catch (AnalyzerException malformed) {
            throw new Contracts.Refused(Contracts.Reason.BEHAVIOR, owner + "." + method.name + method.desc);
        }
        for (int i = 0; i < size; i++) {
            int op = code.get(i).getOpcode();
            if (op >= Opcodes.IRETURN && op <= Opcodes.RETURN || op == Opcodes.ATHROW) graph.edge(i, size);
        }
        operands.forEach((use, values) -> values.forEach(sources -> sources.forEach(source ->
            uses.computeIfAbsent(source, s -> identity()).add(use))));
    }

    /** The first instruction that does something. */
    static AbstractInsnNode entry(MethodNode method) {
        var node = method.instructions.getFirst();
        while (node.getOpcode() < 0) node = node.getNext();
        return node;
    }

    /** The instructions that do something. */
    static List<AbstractInsnNode> code(MethodNode method) {
        return Arrays.stream(method.instructions.toArray()).filter(node -> node.getOpcode() >= 0).toList();
    }

    private static <T> Set<T> identity() { return Collections.newSetFromMap(new IdentityHashMap<>()); }

    // The last execution of each instruction sees the fully merged frame.
    private final class Values extends SourceInterpreter {
        Values() { super(Opcodes.ASM9); }

        private void read(AbstractInsnNode use, List<? extends SourceValue> values) {
            operands.put(use, values.stream().map(value -> value.insns).toList());
        }

        @Override public SourceValue copyOperation(AbstractInsnNode node, SourceValue value) { return value; }

        @Override public SourceValue unaryOperation(AbstractInsnNode node, SourceValue value) {
            if (node.getOpcode() == Opcodes.CHECKCAST) return value;
            read(node, List.of(value));
            return super.unaryOperation(node, value);
        }

        @Override public SourceValue binaryOperation(AbstractInsnNode node, SourceValue a, SourceValue b) {
            read(node, List.of(a, b));
            return super.binaryOperation(node, a, b);
        }

        @Override public SourceValue ternaryOperation(AbstractInsnNode node, SourceValue a, SourceValue b, SourceValue c) {
            read(node, List.of(a, b, c));
            return super.ternaryOperation(node, a, b, c);
        }

        @Override public SourceValue naryOperation(AbstractInsnNode node, List<? extends SourceValue> values) {
            read(node, values);
            return super.naryOperation(node, values);
        }

        @Override public void returnOperation(AbstractInsnNode node, SourceValue value, SourceValue expected) {
            read(node, List.of(value));
        }
    }

    /** Instructions that can produce an operand, in push order. Parameters have none. */
    Set<AbstractInsnNode> source(AbstractInsnNode use, int operand) {
        var values = operands.get(use);
        return values == null || operand >= values.size() ? Set.of() : values.get(operand);
    }

    /** The only producer of an operand, or null for a parameter, a merge or unreachable code. */
    AbstractInsnNode definition(AbstractInsnNode use, int operand) {
        var values = source(use, operand);
        return values.size() == 1 ? values.iterator().next() : null;
    }

    Set<AbstractInsnNode> uses(AbstractInsnNode value) { return uses.getOrDefault(value, Set.of()); }

    /** The only consumer of a value, or null. */
    AbstractInsnNode use(AbstractInsnNode value) {
        var found = uses(value);
        return found.size() == 1 ? found.iterator().next() : null;
    }

    /** Where the straight-line code that computes every operand of an instruction begins. Null when it branches. */
    AbstractInsnNode start(AbstractInsnNode node) {
        int at = code.indexOf(node), base = depths[at] - operands.getOrDefault(node, List.of()).size();
        if (depths[at] < 0) return null;
        for (; depths[at] != base; at--)
            if (at == 0 || graph.predecessors.get(at).cardinality() != 1 || !graph.predecessors.get(at).get(at - 1)) return null;
        while (code.get(at).getOpcode() < 0) at++;
        return code.get(at);
    }

    boolean dominates(AbstractInsnNode first, AbstractInsnNode later) {
        return graph.dominates(code.indexOf(first), code.indexOf(later));
    }

    /** Whether everything behind this instruction can only follow it. */
    boolean owns(AbstractInsnNode first) {
        for (var node = first; node != null; node = node.getNext())
            if (node.getOpcode() >= 0 && !dominates(first, node)) return false;
        return true;
    }

    // An edge dominates only what its target dominates, and only while no other edge enters the target.
    boolean guards(JumpInsnNode branch, boolean taken, AbstractInsnNode later) {
        var target = successor(branch, taken);
        return graph.predecessors.get(code.indexOf(target)).cardinality() == 1 && dominates(target, later);
    }

    AbstractInsnNode successor(JumpInsnNode branch, boolean taken) {
        return taken ? branch.label : branch.getNext();
    }

    /** The code whose execution this branch decides, up to the point where all of its paths meet again. */
    Region region(JumpInsnNode branch) {
        int start = code.indexOf(branch), end = graph.join(start);
        if (end < 0 || end == size) return null;
        var body = Collections.<AbstractInsnNode>newSetFromMap(new IdentityHashMap<>());
        var pending = new ArrayDeque<Integer>(List.of(start));
        while (!pending.isEmpty()) {
            int next = pending.remove();
            if (next == end || !body.add(code.get(next))) continue;
            if (!dominates(branch, code.get(next))) return null;
            graph.successors.get(next).stream().forEach(pending::add);
        }
        return new Region(branch, code.get(end), body);
    }
}
