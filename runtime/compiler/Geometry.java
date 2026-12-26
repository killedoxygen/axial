package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Facts.unique;
import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** Shapes of walls and of block states. */
final class Geometry {
    private static final String ANY = "(Ljava/util/function/Predicate;)Z";
    /** Shape factories by the number of coordinates they take. */
    private static final Map<Integer, String> FACTORIES = Map.of(6, "box", 5, "side", 3, "post");

    /**
     * The game works out what it needs to know about the shape of every block state, and does so again for each world.
     * Here a state of the game's own blocks does it when something first asks. Points: the creation of that record, its write and, where the game
     * keeps one, the answer whether the state is solid with its write. Every read of both follows. Symbols: the record
     * and optionally the answer and the method that finds it.
     */
    static final Pass SHAPES = new Edges("state_shapes", ONE, Geometry::shapes, (site, e) -> {
        String owner = site.owner(), self = "(L" + owner + ";)";
        var points = site.points();
        var shape = site.symbols().get(0);
        boolean solid = site.symbols().size() > 1;
        var open = e.field("axial$open", "Z");
        e.link(site.template());
        e.type.methods.add(creation(points.get(0), points.get(1), self + shape.descriptor()));
        e.type.methods.add(waits(e.program, owner, shape.descriptor().substring(1, shape.descriptor().length() - 1)));
        // A state whose shape depends on the world never gets a record.
        for (var node = points.get(0).at(); node != points.get(1).at(); node = node.getNext())
            if (node.getOpcode() >= 0) e.replace(new Program.Point(owner, points.get(0).method(), node));
        e.replace(points.get(1), new VarInsnNode(ALOAD, 0), new MethodInsnNode(INVOKESTATIC, owner, "axial$first", self + shape.descriptor(), false));
        e.after(points.get(2), new VarInsnNode(ALOAD, 0), new InsnNode(ICONST_1), e.put(open));
        if (solid) {
            e.replace(points.get(3), new InsnNode(POP), new InsnNode(ICONST_2));
            e.replace(points.get(4), e.put(e.field("axial$solid", "B")));
        }
        var reads = points.subList(solid ? 5 : 3, points.size());
        for (var read : reads) e.replace(read, new MethodInsnNode(INVOKESTATIC, owner,
            Symbol.of((FieldInsnNode) read.at()).equals(shape) ? "axial$shape" : "axial$isSolid", self + ((FieldInsnNode) read.at()).desc, false));
        e.movable(reads);
    });

    static final Pass WALLS = new Edges("wall_geometry", ONE, Geometry::walls, (site, e) -> {
        for (var point : site.points()) e.wrap(point, "Geometry", operation((MethodInsnNode) point.at()));
    });

    /** For every state, a kind of support compares each side of the block with the shape that it needs. Blocks have few different sides. */
    static final Pass SUPPORT = Edges.movable("support_shapes", EACH, Geometry::support, (site, e) -> {
        for (var point : site.points()) e.wrap(point, "Shapes", "compare");
    });

    private static List<Pass.Site> support(Program p) {
        var points = new ArrayList<Program.Point>();
        for (var compare : p.facts().shaped("\\((L[^;]+;)\\1L[^;]+;\\)Z")) for (var call : p.facts().calls(compare.owner(), compare.name(), compare.descriptor())) {
            var flow = p.flow(call);
            String shape = Type.getArgumentTypes(compare.descriptor())[0].getDescriptor();
            if (call.at().getOpcode() == INVOKESTATIC && flow.definition(call.at(), 0) instanceof MethodInsnNode side && side.desc.matches("\\(L[^;]+;\\)L[^;]+;") && side.desc.endsWith(shape)
                    && flow.definition(call.at(), 1) instanceof FieldInsnNode needed && needed.desc.equals(shape) && flow.definition(call.at(), 2) instanceof FieldInsnNode) points.add(call);
        }
        return Edges.grouped(points);
    }

    // The record asks each axis whether the shape reaches outside its block and keeps a flag for each side.
    private static List<Pass.Site> shapes(Program p) {
        var records = new TreeSet<String>();
        for (var any : p.facts().calls("java/util/stream/Stream", "anyMatch", ANY))
            if (any.method().name.equals("<init>") && p.code(any.owner()).fields.stream().anyMatch(f -> f.desc.equals("[Z"))) records.add(any.owner());
        return records.stream().map(record -> shapes(p, record)).filter(Objects::nonNull).toList();
    }

    private static Pass.Site shapes(Program p, String record) {
        var users = new TreeSet<>(p.facts().users(record + "."));
        users.remove(record);
        if (users.size() != 1) return null;
        String owner = users.first();
        var create = unique(nodes(p, owner, NEW), point -> ((TypeInsnNode) point.at()).desc.equals(record), record);
        var flow = p.flow(create);
        var write = (FieldInsnNode) unique(flow.uses(create.at()), use -> use.getOpcode() == PUTFIELD, "record");
        var call = unique(flow.uses(create.at()), use -> use.getOpcode() == INVOKESPECIAL, "constructor");
        var shape = Symbol.of(write);
        var points = new ArrayList<>(List.of(create, new Program.Point(owner, create.method(), call), new Program.Point(owner, create.method(), write)));
        var symbols = new ArrayList<>(List.of(shape));
        var reads = reads(p, shape);
        for (var node : create.method().instructions) {
            if (!(node instanceof FieldInsnNode answer) || node.getOpcode() != PUTFIELD || !answer.desc.equals("Z")
                    || !(flow.definition(node, 1) instanceof MethodInsnNode find) || !find.owner.equals(owner) || !find.desc.equals("()Z")
                    || reads.stream().noneMatch(read -> read.method() == p.method(Symbol.of(find)))) continue;
            points.addAll(List.of(new Program.Point(owner, create.method(), find), new Program.Point(owner, create.method(), answer)));
            symbols.addAll(List.of(Symbol.of(answer), Symbol.of(find)));
            reads.addAll(reads(p, Symbol.of(answer)));
        }
        if (!create.method().desc.equals("()V") || symbols.size() > 3 || symbols.stream().filter(s -> !s.descriptor().startsWith("("))
                .anyMatch(s -> !p.facts().users(s.owner() + "." + s.name() + s.descriptor()).equals(Set.of(owner))
                    || nodes(p, owner, PUTFIELD).stream().filter(point -> Symbol.of((FieldInsnNode) point.at()).equals(s)).count() != 1))
            throw new Contracts.Refused(Contracts.Reason.BEHAVIOR, owner);
        points.addAll(reads);
        boolean solid = symbols.size() > 1;
        var template = new Template(p, owner, solid ? new String[]{"Shaped", "Solid"} : new String[]{"Shaped"})
            .type("Shape", record).member("shape", shape);
        if (solid) template.member("calculateSolid", symbols.get(2));
        return new Pass.Site(owner, points, symbols, template);
    }

    private static List<Program.Point> nodes(Program p, String owner, int opcode) {
        var found = new ArrayList<Program.Point>();
        for (var method : p.code(owner).methods) for (var node : method.instructions)
            if (node.getOpcode() == opcode) found.add(new Program.Point(owner, method, node));
        return found;
    }

    private static List<Program.Point> reads(Program p, Symbol field) {
        return new ArrayList<>(nodes(p, field.owner(), GETFIELD).stream().filter(point -> Symbol.of((FieldInsnNode) point.at()).equals(field)).toList());
    }

    /** The original creation on its own. Its only variable is the state. */
    private static MethodNode creation(Program.Point from, Program.Point to, String desc) {
        var method = new MethodNode(ACC_PRIVATE | ACC_STATIC | ACC_SYNTHETIC, "axial$create", desc, null, null);
        method.maxLocals = 1;
        method.maxStack = 5;
        for (var node = from.at(); node != to.at().getNext(); node = node.getNext())
            if (node.getOpcode() >= 0) method.instructions.add(node.clone(Map.of()));
        method.instructions.add(new InsnNode(ARETURN));
        return method;
    }

    /** Whether the block of a state can wait. The state asks its block for every shape. */
    private static MethodNode waits(Program p, String owner, String record) {
        String shape = ")" + unique(p.code(record).fields, field -> (field.access & ACC_STATIC) == 0 && field.desc.startsWith("L"), "shape").desc;
        var blocks = new HashSet<Symbol>();
        for (var method : p.code(owner).methods) if (method.desc.endsWith(shape)) for (var node : method.instructions)
            if (node instanceof MethodInsnNode ask && ask.getOpcode() == INVOKEVIRTUAL && ask.desc.endsWith(shape)
                && p.flow(owner, method).definition(ask, 0) instanceof MethodInsnNode block && block.desc.startsWith("()L")) blocks.add(Symbol.of(block));
        var block = unique(blocks, any -> true, "block");
        var method = new MethodNode(ACC_PRIVATE | ACC_STATIC | ACC_SYNTHETIC, "axial$waits", "(L" + owner + ";)Z", null, null);
        method.maxLocals = 1;
        method.maxStack = 2;
        for (var node : List.of(new VarInsnNode(ALOAD, 0), new MethodInsnNode(INVOKEVIRTUAL, block.owner(), block.name(), block.descriptor(), false),
            new LdcInsnNode(waiting(p, Type.getReturnType(block.descriptor()).getInternalName(), record, shape)),
            Edit.helper("Shapes", "waits", "(Ljava/lang/Object;Ljava/lang/String;)Z"), new InsnNode(IRETURN))) method.instructions.add(node);
        return method;
    }

    /**
     * The game's own blocks, with a space around each name. A block of a mod, or one that a mod changed, can keep what
     * it finds in a map without a lock. Only the one thread that fills it in the game may do so.
     */
    private static String waiting(Program p, String block, String record, String shape) {
        var names = new StringBuilder(" ");
        var calm = new HashMap<Symbol, Boolean>();
        for (var pending = new ArrayDeque<>(List.of(block)); !pending.isEmpty();) {
            String type = pending.poll();
            if (!p.game(type)) continue;
            if (steady(p, type, record, shape, calm)) names.append(type.replace('/', '.')).append(' ');
            pending.addAll(p.facts().subclasses(type));
        }
        return names.toString();
    }

    /** Whether the record of a block comes from the game's own code alone, which fills nothing on the way. */
    private static boolean steady(Program p, String type, String record, String shape, Map<Symbol, Boolean> calm) {
        var reached = new HashSet<Symbol>();
        for (String at = type; p.contains(at); at = p.type(at).parent()) for (var method : p.code(at).methods) if (method.desc.endsWith(shape)) reached.add(new Symbol(at, method.name, method.desc));
        var creation = unique(p.code(record).methods, method -> method.name.equals("<init>") && (method.access & ACC_SYNTHETIC) == 0, record);
        String state = Type.getArgumentTypes(creation.desc)[0].getInternalName();
        reached.add(new Symbol(record, creation.name, creation.desc));
        for (var pending = new ArrayDeque<>(reached); !pending.isEmpty();) {
            var from = pending.poll();
            if (!calm.computeIfAbsent(from, any -> calm(p, any))) return false;
            for (var node : p.method(from).instructions) {
                Symbol next = node instanceof MethodInsnNode call ? Symbol.of(call) : null;
                if (node instanceof InvokeDynamicInsnNode site) for (Object argument : site.bsmArgs) if (argument instanceof Handle target) next = new Symbol(target.getOwner(), target.getName(), target.getDesc());
                if (next == null || !p.game(next.owner())) continue;
                // The block and its state answer for each other. Both can have an answer of their own.
                String at = next.owner();
                if (node.getOpcode() == INVOKEVIRTUAL) for (String own : List.of(type, state)) if (p.assignable(at, own)) at = own;
                if (!p.assignable(at, type) && !p.assignable(at, state)) continue;
                while (p.contains(at) && !p.declares(at, next.name(), next.descriptor())) at = p.type(at).parent();
                next = new Symbol(at, next.name(), next.descriptor());
                if (p.contains(at) && reached.add(next)) pending.add(next);
            }
        }
        return true;
    }

    /** Whether a method is as in the game and fills nothing. Some blocks fill their map with it when they are created, and then it only reads. */
    private static boolean calm(Program p, Symbol from) {
        if (!p.same(from.owner(), from.name() + from.descriptor())) return false;
        if (from.name().equals("<init>") || p.code(from.owner()).methods.stream().anyMatch(method -> method.name.equals("<init>") && Arrays.stream(method.instructions.toArray())
            .anyMatch(node -> node instanceof MethodInsnNode call && Symbol.of(call).equals(from)))) return true;
        return Arrays.stream(p.method(from).instructions.toArray()).noneMatch(node -> node.getOpcode() == PUTFIELD || node.getOpcode() == PUTSTATIC || node instanceof MethodInsnNode call
            && call.getOpcode() != INVOKESTATIC && call.owner.matches("(java/util|it/unimi|com/google)/.*") && call.name.matches("(put|comput|add).*"));
    }

    // Wall outlines come from one factory: six measures and a map of finished shapes, or two and a function.
    private static List<Pass.Site> walls(Program p) {
        var sites = new ArrayList<Pass.Site>();
        for (var factory : p.facts().declared("(FFFFFF)Ljava/util/Map;")) sites.add(wall(p, factory, 9, 0, 3));
        for (var factory : p.facts().declared("(FF)Ljava/util/function/Function;")) sites.add(wall(p, factory, 3, 2, 1));
        sites.removeIf(Objects::isNull);
        return sites;
    }

    private static Pass.Site wall(Program p, Symbol factory, int boxes, int turns, int joins) {
        var counts = new HashMap<String, Integer>();
        var points = new ArrayList<Program.Point>();
        for (var method : p.code(factory.owner()).methods) for (var node : method.instructions) {
            if (!(node instanceof MethodInsnNode call) || call.getOpcode() != INVOKESTATIC) continue;
            String operation = operation(call);
            if (operation == null || !operation.equals("union") && method != p.method(factory)) continue;
            counts.merge(FACTORIES.containsValue(operation) ? "box" : operation, 1, Integer::sum);
            points.add(new Program.Point(factory.owner(), method, call));
        }
        return counts.equals(turns == 0 ? Map.of("box", boxes, "union", joins) : Map.of("box", boxes, "rotate", turns, "union", joins))
            ? new Pass.Site(factory.owner(), points, List.of(factory)) : null;
    }

    private static String operation(MethodInsnNode call) {
        var arguments = Type.getArgumentTypes(call.desc);
        var result = Type.getReturnType(call.desc);
        if (result.getSort() != Type.OBJECT) return null;
        if (Arrays.stream(arguments).allMatch(Type.DOUBLE_TYPE::equals)) return FACTORIES.get(arguments.length);
        if (arguments.length == 2 && arguments[0].equals(result) && arguments[1].equals(result)) return "union";
        return arguments.length == 1 && arguments[0].getSort() == Type.OBJECT && result.getDescriptor().equals("Ljava/util/Map;") ? "rotate" : null;
    }
}
