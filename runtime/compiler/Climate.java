package axial;

import java.util.*;
import java.util.stream.Stream;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** How the game looks for a climate. It asks for 400,000 places whenever a world opens, only to find the strongholds. */
final class Climate {
    private static final String FUTURE = "java/util/concurrent/CompletableFuture", RESULT = ")L" + FUTURE + ";", THREADS = "Ljava/util/concurrent/Executor;",
        SEARCH = "Ljava/util/function/Supplier;", PLACE = "Laxial/runtime/Place;", KNOWN = "axial$known";
    /** Temperature, humidity, distance to the sea, erosion, depth and weirdness. */
    private static final int QUESTIONS = 6;

    /** Create: where a place comes into being. Ask: how one part of the formula answers for it. */
    private record Question(Program.Point create, Symbol ask) {}

    private static List<Question> questions(Program p) {
        var found = new ArrayList<Question>();
        for (var climate : p.facts().shaped("\\(III\\)L[^;]+;")) {
            var method = p.method(climate);
            for (var node : method.instructions) {
                if (!(node instanceof MethodInsnNode create) || !create.name.equals("<init>") || !create.desc.equals("(III)V") || !p.contains(create.owner)) continue;
                var flow = p.flow(climate.owner(), method);
                var place = flow.definition(create, 0);
                var asks = Stream.of(method.instructions.toArray()).filter(ask -> ask instanceof MethodInsnNode call && call.desc.matches("\\(L[^;]+;\\)D")
                    && place != null && flow.definition(call, 1) == place && flow.dominates(create, call)).map(Symbol::of).toList();
                if (asks.size() == QUESTIONS && Set.copyOf(asks).size() == 1) found.add(new Question(new Program.Point(climate.owner(), method, create), asks.get(0)));
            }
        }
        return found;
    }

    /** The parts of the formula that are one noise. Points: every return. */
    private static List<Pass.Site> noises(Program p, Symbol ask, String place) {
        var sites = new ArrayList<Pass.Site>();
        var pending = new ArrayDeque<>(List.of(ask.owner()));
        for (var seen = new HashSet<String>(); !pending.isEmpty();) for (String type : p.facts().implementors(pending.poll())) {
            if (!seen.add(type)) continue;
            pending.add(type);
            if (p.type(type).isInterface() || !p.declares(type, ask.name(), ask.descriptor())) continue;
            var method = p.method(new Symbol(type, ask.name(), ask.descriptor()));
            var nodes = List.of(method.instructions.toArray());
            if (nodes.stream().filter(node -> node instanceof MethodInsnNode call && call.getOpcode() != INVOKESTATIC && call.desc.equals("(DDD)D")).count() != 1) continue;
            sites.add(new Pass.Site(type, Stream.concat(Stream.of(Flow.entry(method)), nodes.stream().filter(node -> node.getOpcode() == DRETURN))
                .map(node -> new Program.Point(type, method, node)).toList(), List.of(new Symbol(place, KNOWN, PLACE))));
        }
        return sites;
    }

    /**
     * A place remembers its noises. Points: none for the class of the place, where it is created for the one that asks,
     * and the entry and every return for a noise. Symbols: what the place knows.
     */
    static final Pass NOISES = new Pass() {
        @Override public String id() { return "climate_noises"; }
        @Override public Cardinality expects() { return EACH; }

        @Override public List<Site> match(Program p) {
            var questions = questions(p);
            if (questions.isEmpty()) return List.of();
            var question = Facts.unique(questions, each -> true, "climate");
            String place = ((MethodInsnNode) question.create.at()).owner;
            var known = List.of(new Symbol(place, KNOWN, PLACE));
            var sites = noises(p, question.ask, place);
            if (sites.isEmpty()) return List.of();
            return Stream.concat(Stream.of(new Site(place, List.of(), known), new Site(question.create.owner(), List.of(question.create), known)), sites.stream()).toList();
        }

        @Override public void rewrite(Site site, Edit e) {
            var known = site.symbols().get(0);
            if (site.points().isEmpty()) {
                e.open(KNOWN, PLACE);
                return;
            }
            var first = site.points().get(0);
            if (site.points().size() == 1) {
                e.after(first, new InsnNode(DUP), new FieldInsnNode(GETSTATIC, "axial/runtime/Place", "EMPTY", PLACE), new FieldInsnNode(PUTFIELD, known.owner(), KNOWN, PLACE));
                return;
            }
            int asked = e.parameter(first, 0).var;
            var other = new LabelNode();
            var own = new LabelNode();
            e.enter(first, new VarInsnNode(ALOAD, asked), new TypeInsnNode(INSTANCEOF, known.owner()), new JumpInsnNode(IFEQ, own), new VarInsnNode(ALOAD, asked),
                new TypeInsnNode(CHECKCAST, known.owner()), read(known), new VarInsnNode(ALOAD, 0), Edit.helper("Place", "find", "(" + PLACE + "Ljava/lang/Object;)D"),
                // Only a number equals itself.
                new InsnNode(DUP2), new InsnNode(DUP2), new InsnNode(DCMPL), new JumpInsnNode(IFNE, other), new InsnNode(DRETURN), other, new InsnNode(POP2), own);
            for (var end : site.points().subList(1, site.points().size())) {
                var given = new LabelNode();
                e.before(end, new VarInsnNode(ALOAD, asked), new TypeInsnNode(INSTANCEOF, known.owner()), new JumpInsnNode(IFEQ, given), new VarInsnNode(ALOAD, asked),
                    // The value, the place, what that knows and the value again.
                    new TypeInsnNode(CHECKCAST, known.owner()), new InsnNode(DUP_X2), read(known), new InsnNode(DUP_X2), new InsnNode(POP), new InsnNode(DUP2_X2),
                    new VarInsnNode(ALOAD, 0), Edit.helper("Place", "with", "(" + PLACE + "DLjava/lang/Object;)" + PLACE), new FieldInsnNode(PUTFIELD, known.owner(), KNOWN, PLACE), given);
            }
        }

        private static FieldInsnNode read(Symbol known) { return new FieldInsnNode(GETFIELD, known.owner(), known.name(), known.descriptor()); }
    };

    /** Every number of the formula that shifts the corners, wherever a release keeps its parts. */
    private static final Set<Object> SHIFT = Set.of(6364136223846793005L, 1442695040888963407L, 1024L, 1024.0, 0.5, 0.9);

    private static Set<Object> numbers(Program p, Symbol formula, Set<Symbol> seen) {
        var found = new HashSet<Object>();
        if (!seen.add(formula)) return found;
        for (var node : p.method(formula).instructions) {
            if (node instanceof LdcInsnNode number) found.add(number.cst);
            else if (node.getOpcode() == SIPUSH) found.add((long) ((IntInsnNode) node).operand);
            else if (node instanceof MethodInsnNode call && call.getOpcode() == INVOKESTATIC && p.contains(call.owner)) found.addAll(numbers(p, Symbol.of(call), seen));
        }
        return found;
    }

    /** Point: the entry of the method that says how far a corner of the grid of biomes is away. */
    static final Pass CORNERS = new Pass() {
        private static final String DISTANCE = "(JIIIDDD)D";
        @Override public String id() { return "biome_corners"; }
        @Override public Cardinality expects() { return ONE; }

        @Override public List<Site> match(Program p) {
            return p.facts().declared(DISTANCE).stream().filter(formula -> (p.method(formula).access & ACC_STATIC) != 0 && numbers(p, formula, new HashSet<>()).equals(SHIFT))
                .map(formula -> new Program.Point(formula.owner(), p.method(formula), Flow.entry(p.method(formula))))
                .map(point -> new Site(point.owner(), List.of(point), List.of())).toList();
        }

        @Override public void rewrite(Site site, Edit e) {
            e.enter(site.points().get(0), new VarInsnNode(LLOAD, 0), new VarInsnNode(ILOAD, 2), new VarInsnNode(ILOAD, 3), new VarInsnNode(ILOAD, 4),
                new VarInsnNode(DLOAD, 5), new VarInsnNode(DLOAD, 7), new VarInsnNode(DLOAD, 9), Edit.helper("Corner", "distance", DISTANCE), new InsnNode(DRETURN));
        }
    };

    /**
     * Point: where a loop hands out the searches for a ring of structures around the middle of the world. The game waits
     * for them only when it makes new land.
     */
    static final Pass TURNS = Edges.movable("search_turns", ONE, p -> p.facts().calls(FUTURE, "supplyAsync", "(" + SEARCH + THREADS + RESULT).stream()
        .filter(call -> call.method().desc.endsWith(RESULT) && Stream.of(call.method().instructions.toArray()).anyMatch(node -> node instanceof LdcInsnNode number && number.cst.equals(Math.PI))
            && Stream.of(call.method().instructions.toArray()).anyMatch(node -> Facts.is(node, "java/lang/Math", "cos", "(D)D")))
        .map(call -> new Pass.Site(call.owner(), List.of(call), List.of())).toList(), (site, e) -> e.replace(site.points().get(0),
            // The search and its threads stay below what the second way to these threads needs.
            new InsnNode(DUP), new InsnNode(LCONST_1), new InsnNode(DUP2_X1), new InsnNode(POP2),
            new FieldInsnNode(GETSTATIC, "java/util/concurrent/TimeUnit", "MILLISECONDS", "Ljava/util/concurrent/TimeUnit;"), new InsnNode(SWAP),
            new MethodInsnNode(INVOKESTATIC, FUTURE, "delayedExecutor", "(JLjava/util/concurrent/TimeUnit;" + THREADS + ")" + THREADS, false),
            Edit.helper("Turns", "supply", "(" + SEARCH + THREADS + THREADS + RESULT)));
}
