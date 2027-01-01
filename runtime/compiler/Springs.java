package axial;

import java.util.*;
import java.util.regex.Pattern;
import java.util.stream.*;
import org.objectweb.asm.tree.*;

import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** Where water and lava lie below the ground. The game searches the springs around every block that isn't stone. */
final class Springs implements Pass {
    static final Pass NEAREST = new Springs();
    private static final String SPRINGS = "axial$springs", NEAR = "Laxial/runtime/Nearest;";

    @Override public String id() { return "nearest_springs"; }
    @Override public Cardinality expects() { return ONE; }

    /** What the instructions of a search say about its variables. */
    private record Search(AbstractInsnNode start, List<VarInsnNode> cell, List<MethodInsnNode> places, List<VarInsnNode> block, VarInsnNode place, VarInsnNode name, VarInsnNode world, MethodInsnNode at,
        AbstractInsnNode quiet, AbstractInsnNode ask, List<VarInsnNode> distances, List<VarInsnNode> names) {}

    @Override public List<Site> match(Program p) {
        var sites = new ArrayList<Site>();
        for (var fill : p.facts().calls("java/util/Arrays", "fill", "([JJ)V")) {
            if (!fill.method().name.equals("<init>")) continue;
            for (var method : p.methods(fill.owner())) {
                var search = search(method);
                if (search == null) continue;
                var nodes = Stream.of(List.of(search.start), search.cell, search.places, search.block, List.of(search.place, search.name, search.world, search.at, search.quiet, search.ask),
                    search.distances, search.names).flatMap(List::stream);
                sites.add(new Site(fill.owner(), Stream.concat(Stream.of(fill), nodes.map(node -> new Program.Point(fill.owner(), method, node))).toList(),
                    List.of(p.only(fill.owner(), "[L" + search.at.owner + ";"))));
            }
        }
        return sites;
    }

    private static AbstractInsnNode next(AbstractInsnNode node) { do node = node.getNext(); while (node != null && node.getOpcode() < 0); return node; }
    private static AbstractInsnNode previous(AbstractInsnNode node) { do node = node.getPrevious(); while (node != null && node.getOpcode() < 0); return node; }
    private static boolean loads(AbstractInsnNode node, int variable) { return node instanceof VarInsnNode load && load.getOpcode() < ISTORE && load.var == variable; }

    private static Search search(MethodNode method) {
        var code = Flow.code(method);
        var places = code.stream().filter(node -> node instanceof MethodInsnNode call && call.getOpcode() == INVOKESTATIC && call.desc.equals("(J)I")).map(MethodInsnNode.class::cast).toList();
        var loops = code.stream().filter(node -> node.getOpcode() == IF_ICMPGT && previous(node).getOpcode() == ICONST_1 && previous(previous(node)).getOpcode() == ILOAD).toList();
        var nearer = code.stream().filter(node -> node.getOpcode() == IF_ICMPLT).map(JumpInsnNode.class::cast).toList();
        if (places.size() != 3 || loops.size() != 3 || nearer.size() < 3 || nearer.size() > 4) return null;

        var cell = new ArrayList<VarInsnNode>();
        for (var loop : loops) {
            int counter = ((VarInsnNode) previous(previous(loop))).var;
            var begin = previous(previous(previous(loop)));
            if (begin.getOpcode() != ISTORE || ((VarInsnNode) begin).var != counter) return null;
            var sums = code.stream().filter(node -> node.getOpcode() == IADD && loads(previous(node), counter) && previous(previous(node)).getOpcode() == ILOAD).toList();
            if (sums.size() != 1) return null;
            cell.add((VarInsnNode) previous(previous(sums.get(0))));
        }
        var start = previous(previous(previous(previous(loops.get(0)))));
        if (start.getOpcode() != ICONST_0) return null;

        var block = new ArrayList<VarInsnNode>();
        for (var place : places) {
            if (!(next(place) instanceof VarInsnNode from) || from.getOpcode() != ILOAD || next(from).getOpcode() != ISUB) return null;
            block.add(from);
        }

        // Each comparison is followed by what moves down a rank. Only the new distance and the name of the spring come from outside.
        var distances = new ArrayList<VarInsnNode>();
        var moves = new ArrayList<Map<Integer, VarInsnNode>>();
        for (var compare : nearer) {
            if (!(previous(compare) instanceof VarInsnNode) || !(previous(previous(compare)) instanceof VarInsnNode known)) return null;
            distances.add(known);
            var moved = new LinkedHashMap<Integer, VarInsnNode>();
            for (var node = next(compare); node instanceof VarInsnNode from && next(from) instanceof VarInsnNode to && to.getOpcode() >= ISTORE; node = next(to)) moved.put(from.var, to);
            moves.add(moved);
        }
        int distance = ((VarInsnNode) previous(nearer.get(0))).var;
        var given = new HashSet<>(moves.get(0).keySet());
        moves.forEach(moved -> given.retainAll(moved.keySet()));
        if (!given.remove(distance) || given.size() != 1) return null;
        int spring = given.iterator().next();
        var names = new ArrayList<VarInsnNode>();
        for (int i = 0; i < moves.size(); i++) {
            if (!loads(previous(nearer.get(i)), distance) || moves.get(i).get(distance).var != distances.get(i).var || moves.get(i).size() != 2 * (moves.size() - i)) return null;
            names.add(moves.get(i).get(spring));
        }
        var place = code.stream().filter(node -> node.getOpcode() == LALOAD).map(Springs::previous).toList();
        // What the world has at this height, which the game asks first, and that there is nothing to tell about a block of stone.
        var world = code.stream().filter(node -> node instanceof MethodInsnNode call && call.desc.startsWith("(III)L") && next(call).getOpcode() == ASTORE).findFirst().map(Springs::next).orElse(null);
        if (place.size() != 1 || place.get(0).getOpcode() != ILOAD || world == null) return null;
        String type = org.objectweb.asm.Type.getReturnType(((MethodInsnNode) previous(world)).desc).getInternalName(), state = org.objectweb.asm.Type.getReturnType(method.desc).getDescriptor();
        var at = code.stream().filter(node -> node instanceof MethodInsnNode call && call.owner.equals(type) && call.desc.equals("(I)" + state)).findFirst();
        var quiet = code.stream().filter(node -> node instanceof FieldInsnNode field && field.getOpcode() == PUTFIELD && field.desc.equals("Z") && previous(field).getOpcode() == ICONST_0).findFirst();
        var ask = code.stream().filter(node -> node instanceof MethodInsnNode call && call.desc.matches("\\([IJ]\\)L" + Pattern.quote(type) + ";")).findFirst();
        if (at.isEmpty() || quiet.isEmpty() || ask.isEmpty()) return null;
        return new Search(start, cell, places, block, (VarInsnNode) place.get(0), (VarInsnNode) previous(names.get(0)), (VarInsnNode) world, (MethodInsnNode) at.get(), quiet.get(), ask.get(), distances, names);
    }

    @Override public void rewrite(Site site, Edit e) {
        var springs = e.field(SPRINGS, NEAR);
        var points = site.points();
        int ranks = (points.size() - 17) / 2;
        e.after(points.get(0), new VarInsnNode(ALOAD, 0), new TypeInsnNode(NEW, "axial/runtime/Nearest"), new InsnNode(DUP), new InsnNode(ICONST_0 + ranks),
            new MethodInsnNode(INVOKESPECIAL, "axial/runtime/Nearest", "<init>", "(I)V", false), e.put(springs));
        var near = List.of(new VarInsnNode(ALOAD, 0), e.get(springs));
        var asked = new ArrayList<>(points.subList(2, 5));
        asked.addAll(points.subList(8, 11));
        int world = ((VarInsnNode) points.get(13).at()).var;
        var go = new LabelNode();
        var air = new LabelNode();
        var again = new LabelNode();
        var done = new LabelNode();

        boolean number = points.get(12).at().getOpcode() == ILOAD;
        var search = new ArrayList<AbstractInsnNode>(List.of(again));
        search.addAll(copies(near));
        search.addAll(copies(asked.stream().map(Program.Point::at).toList()));
        search.addAll(List.of(new VarInsnNode(ALOAD, world), new VarInsnNode(ALOAD, 0), e.get(site.symbols().get(0)),
            Edit.helper("Nearest", "unasked", "(" + NEAR + "IIIIIILjava/lang/Object;[Ljava/lang/Object;)J"), new InsnNode(DUP2), new LdcInsnNode(Long.MIN_VALUE), new InsnNode(LCMP), new JumpInsnNode(IFEQ, done)));
        if (number) search.add(new InsnNode(L2I));
        var spring = points.get(17 + ranks);
        search.addAll(List.of(copy(spring), new VarInsnNode(ALOAD, 0), new VarInsnNode(number ? ILOAD : LLOAD, ((VarInsnNode) spring.at()).var), copy(points.get(16)), new InsnNode(POP), new JumpInsnNode(GOTO, again),
            done, new InsnNode(POP2)));
        search.addAll(copies(near));
        search.addAll(copies(asked.subList(0, 3).stream().map(Program.Point::at).toList()));
        search.addAll(List.of(new VarInsnNode(ALOAD, world), Edit.helper("Nearest", "calm", "(" + NEAR + "IIILjava/lang/Object;)Z"), new JumpInsnNode(IFEQ, go)));
        // There is air where it is the same as far above everything.
        search.addAll(List.of(new VarInsnNode(ALOAD, world), copy(points.get(9)), copy(points.get(14)), new InsnNode(DUP), new VarInsnNode(ALOAD, world),
            new LdcInsnNode(Integer.MAX_VALUE), copy(points.get(14)), new JumpInsnNode(IF_ACMPEQ, air), new InsnNode(POP), new JumpInsnNode(GOTO, go), air,
            new VarInsnNode(ALOAD, 0), new InsnNode(ICONST_0), copy(points.get(15)), new InsnNode(ARETURN), go));

        search.addAll(copies(near));
        search.addAll(copies(asked.stream().map(Program.Point::at).toList()));
        search.add(Edit.helper("Nearest", "search", "(" + NEAR + "IIIIII)I"));
        for (int rank = 0; rank < ranks; rank++) {
            search.addAll(copies(near));
            search.addAll(List.of(new InsnNode(ICONST_0 + rank), Edit.helper("Nearest", "distance", "(" + NEAR + "I)I"), new VarInsnNode(ISTORE, ((VarInsnNode) points.get(17 + rank).at()).var)));
            search.addAll(copies(near));
            search.addAll(List.of(new InsnNode(ICONST_0 + rank), Edit.helper("Nearest", "name", "(" + NEAR + "I)J")));
            if (number) search.add(new InsnNode(L2I));
            search.add(copy(points.get(17 + ranks + rank)));
        }
        e.replace(points.get(1), search.toArray(AbstractInsnNode[]::new));

        // The first of the three places is asked when the spring is known.
        var learn = new ArrayList<AbstractInsnNode>();
        for (int i = 5; i < 8; i++) learn.addAll(List.of(previous(points.get(5).at()).clone(Map.of()), copy(points.get(i))));
        learn.addAll(List.of(copy(points.get(11)), copy(points.get(12))));
        if (number) learn.add(new InsnNode(I2L));
        learn.addAll(copies(near));
        learn.add(Edit.helper("Nearest", "learn", "(IIIIJ" + NEAR + ")V"));
        e.before(points.get(5), learn.toArray(AbstractInsnNode[]::new));
    }

    private static AbstractInsnNode copy(Program.Point point) { return point.at().clone(Map.of()); }
    private static List<AbstractInsnNode> copies(List<? extends AbstractInsnNode> nodes) { return nodes.stream().map(node -> node.clone(Map.of())).toList(); }
}
