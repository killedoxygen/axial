package axial;

import java.util.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/** Which instructions of one method can follow each other. The index behind the last one stands for every way out. */
final class Graph {
    final List<BitSet> successors = new ArrayList<>(), predecessors = new ArrayList<>();
    private final int exit;
    private int[] dominators, postdominators;

    Graph(int size) {
        exit = size;
        for (int i = 0; i <= size; i++) {
            successors.add(new BitSet());
            predecessors.add(new BitSet());
        }
    }

    /** Every path up to one instruction, or up to a return. An error can also continue in a handler of this method. */
    static Graph paths(MethodNode method, AbstractInsnNode end, boolean errors) {
        var code = method.instructions;
        var graph = new Graph(code.size());
        for (int i = 0; i < graph.exit; i++) {
            var node = code.get(i);
            int op = node.getOpcode();
            if (node == end || end == null && op >= IRETURN && op <= RETURN) {
                graph.edge(i, graph.exit);
                continue;
            }
            var targets = new ArrayList<LabelNode>();
            if (node instanceof JumpInsnNode jump) targets.add(jump.label);
            if (node instanceof TableSwitchInsnNode table) { targets.addAll(table.labels); targets.add(table.dflt); }
            if (node instanceof LookupSwitchInsnNode table) { targets.addAll(table.labels); targets.add(table.dflt); }
            for (var label : targets) graph.edge(i, code.indexOf(label));
            boolean leaves = op >= IRETURN && op <= RETURN || op == ATHROW || op == GOTO || op == TABLESWITCH || op == LOOKUPSWITCH;
            if (!leaves && i + 1 < graph.exit) graph.edge(i, i + 1);
        }
        if (errors) for (var block : method.tryCatchBlocks)
            for (int i = code.indexOf(block.start), last = code.indexOf(block.end); i < last; i++)
                if (code.get(i).getOpcode() >= 0 && code.get(i) != end) graph.edge(i, code.indexOf(block.handler));
        return graph;
    }

    void edge(int from, int to) {
        successors.get(from).set(to);
        predecessors.get(to).set(from);
    }

    boolean dominates(int first, int later) {
        if (dominators == null) dominators = tree(0, successors, predecessors);
        while (later != first && later >= 0 && dominators[later] != later) later = dominators[later];
        return later == first;
    }

    /** Everything that each path to the exit passes, from the last instruction back to the first. */
    List<Integer> required() {
        if (dominators == null) dominators = tree(0, successors, predecessors);
        var found = new ArrayList<Integer>();
        for (int next = dominators[exit]; next >= 0; next = next == 0 ? -1 : dominators[next]) found.add(next);
        return found;
    }

    /** Where all paths from an instruction meet again, or a negative index. */
    int join(int from) {
        if (postdominators == null) postdominators = tree(exit, predecessors, successors);
        return postdominators[from];
    }

    /** Everything on some way to the exit. Code that never gets there counts as a whole. */
    BitSet passed() {
        var forward = reached(0);
        if (!forward.get(exit)) return forward;
        forward.and(reach(exit, predecessors));
        return forward;
    }

    BitSet reached(int from) { return reach(from, successors); }

    private static BitSet reach(int from, List<BitSet> edges) {
        var found = new BitSet();
        var pending = new ArrayDeque<Integer>(List.of(from));
        found.set(from);
        while (!pending.isEmpty()) edges.get(pending.remove()).stream().filter(i -> !found.get(i)).forEach(i -> {
            found.set(i);
            pending.add(i);
        });
        return found;
    }

    // Cooper, Harvey and Kennedy's iteration over reverse postorder.
    private static int[] tree(int root, List<BitSet> next, List<BitSet> previous) {
        int[] order = new int[next.size()], nodes = new int[next.size()], tree = new int[next.size()];
        Arrays.fill(order, -1);
        Arrays.fill(tree, -1);
        int count = 0;
        var visited = new BitSet();
        var stack = new ArrayDeque<int[]>();
        visited.set(root);
        stack.push(new int[]{root, 0});
        while (!stack.isEmpty()) {
            int[] top = stack.peek();
            int child = next.get(top[0]).nextSetBit(top[1]);
            if (child < 0) {
                stack.pop();
                order[top[0]] = count;
                nodes[count++] = top[0];
            } else {
                top[1] = child + 1;
                if (!visited.get(child)) {
                    visited.set(child);
                    stack.push(new int[]{child, 0});
                }
            }
        }
        tree[root] = root;
        for (boolean changed = true; changed;) {
            changed = false;
            for (int i = count - 2; i >= 0; i--) {
                int node = nodes[i], parent = -1;
                for (int p = previous.get(node).nextSetBit(0); p >= 0; p = previous.get(node).nextSetBit(p + 1)) {
                    if (tree[p] < 0) continue;
                    int other = p;
                    if (parent < 0) parent = p;
                    while (other != parent) {
                        while (order[other] < order[parent]) other = tree[other];
                        while (order[parent] < order[other]) parent = tree[parent];
                    }
                }
                if (tree[node] != parent) {
                    tree[node] = parent;
                    changed = true;
                }
            }
        }
        return tree;
    }
}
