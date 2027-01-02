package axial;

import java.util.*;
import java.util.stream.Stream;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** How the game blends the colours of biomes. It asks for the biome of every block again for each block around it. */
final class Colour {
    private static final String TINT = "axial/runtime/Tint", LOCK = "java/util/concurrent/locks/ReentrantReadWriteLock$WriteLock";

    /** The colour of one block in the loop: its place, how the game works out its colour from there on, and where it keeps that. */
    private record Block(MethodInsnNode place, AbstractInsnNode colour, AbstractInsnNode last) {}

    private static boolean loads(AbstractInsnNode node, int variable) { return node instanceof VarInsnNode load && load.getOpcode() == ALOAD && load.var == variable; }
    private static boolean calls(AbstractInsnNode node, String shape) { return node instanceof MethodInsnNode call && call.desc.matches(shape); }

    /** Only the biome at the place may decide, and only for the colour that the caller asks for. */
    private static Block block(MethodNode method) {
        var code = Flow.code(method);
        for (int i = 0; i < code.size() - 16; i++) {
            if (!(code.get(i) instanceof MethodInsnNode place) || !place.desc.startsWith("(III)L") || code.get(i + 1).getOpcode() != POP) continue;
            int at = i + 4, here = code.get(at) instanceof VarInsnNode load ? load.var : -1;
            if (!loads(code.get(i + 2), 2) || !loads(code.get(i + 3), 0) || !loads(code.get(at++), here) || !calls(code.get(at++), "\\(L[^;]+;\\)L[^;]+;")) continue;
            if (calls(code.get(at), "\\(\\)Ljava/lang/Object;") && code.get(at + 1).getOpcode() == CHECKCAST) at += 2;
            boolean same = true;
            for (int side = 0; side < 2; side++) same &= loads(code.get(at++), here) && calls(code.get(at++), "\\(\\)I") && code.get(at++).getOpcode() == I2D;
            if (same && calls(code.get(at), "\\(L[^;]+;DD\\)I") && code.get(at + 1).getOpcode() == ISTORE) return new Block(place, code.get(i + 2), code.get(at + 1));
        }
        return null;
    }

    /**
     * Points: the entry of the blend, the call that sets the next place, what follows it and where the colour is kept,
     * or the entries of the methods that forget blended colours.
     */
    static final Pass BLEND = new Pass() {
        @Override public String id() { return "colour_blend"; }
        @Override public Cardinality expects() { return EACH; }

        @Override public List<Site> match(Program p) {
            var blends = new ArrayList<Site>();
            for (var blend : p.facts().shaped("\\(L[^;]+;L[^;]+;\\)I")) {
                var method = p.method(blend);
                if ((method.access & (ACC_STATIC | ACC_ABSTRACT)) != 0 || block(method) == null) continue;
                var block = block(method);
                blends.add(new Site(blend.owner(), Stream.of(Flow.entry(method), block.place, block.colour, block.last).map(node -> new Program.Point(blend.owner(), method, node)).toList(), List.of()));
            }
            var forgets = new LinkedHashMap<String, Map<MethodNode, Program.Point>>();
            for (var lock : p.facts().calls(LOCK, "lock", "()V"))
                if (lock.method().desc.equals("()V") || lock.method().desc.equals("(II)V"))
                    forgets.computeIfAbsent(lock.owner(), owner -> new LinkedHashMap<>()).put(lock.method(), new Program.Point(lock.owner(), lock.method(), Flow.entry(lock.method())));
            forgets.keySet().removeIf(type -> p.code(type).fields.stream().noneMatch(field -> field.desc.equals("Ljava/lang/ThreadLocal;")));
            if (blends.size() != 1 || forgets.size() != 1 || forgets.values().iterator().next().size() != 2) return List.of();
            forgets.forEach((type, points) -> blends.add(new Site(type, List.copyOf(points.values()), List.of())));
            return blends;
        }

        @Override public void rewrite(Site site, Edit e) {
            var points = site.points();
            if (points.size() == 2) {
                for (var point : points) e.enter(point, Edit.helper("Tint", "forget", "()V"));
                return;
            }
            int tint = points.get(0).method().maxLocals, time = tint + 1, x = tint + 2, y = tint + 3, z = tint + 4, colour = ((VarInsnNode) points.get(3).at()).var;
            e.enter(points.get(0), new VarInsnNode(ALOAD, 0), new VarInsnNode(ALOAD, 2), Edit.helper("Tint", "of", "(Ljava/lang/Object;Ljava/lang/Object;)L" + TINT + ";"), new VarInsnNode(ASTORE, tint),
                Edit.helper("Tint", "time", "()I"), new VarInsnNode(ISTORE, time));
            e.before(points.get(1), new VarInsnNode(ISTORE, z), new VarInsnNode(ISTORE, y), new VarInsnNode(ISTORE, x), new VarInsnNode(ILOAD, x), new VarInsnNode(ILOAD, y), new VarInsnNode(ILOAD, z));
            var ask = new LabelNode();
            var next = new LabelNode();
            e.before(points.get(2), Stream.concat(place(tint, time, x, y, z), Stream.of(new MethodInsnNode(INVOKEVIRTUAL, TINT, "knows", "(IIII)Z", false), new JumpInsnNode(IFEQ, ask),
                new VarInsnNode(ALOAD, tint), new MethodInsnNode(INVOKEVIRTUAL, TINT, "colour", "()I", false), new VarInsnNode(ISTORE, colour), new JumpInsnNode(GOTO, next), ask)).toArray(AbstractInsnNode[]::new));
            e.after(points.get(3), Stream.concat(place(tint, time, x, y, z), Stream.of(new VarInsnNode(ILOAD, colour), new MethodInsnNode(INVOKEVIRTUAL, TINT, "learn", "(IIIII)V", false), next)).toArray(AbstractInsnNode[]::new));
        }

        private static Stream<AbstractInsnNode> place(int tint, int... numbers) {
            return Stream.concat(Stream.of(new VarInsnNode(ALOAD, tint)), Arrays.stream(numbers).mapToObj(number -> new VarInsnNode(ILOAD, number)));
        }
    };

    private Colour() {}
}
