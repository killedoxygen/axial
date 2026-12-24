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
     * Here a state does it when something first asks. Points: the creation of that record, its write and, where the game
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
        // Nothing is known yet. A state whose shape depends on the world never gets a record.
        for (var node = points.get(0).at(); node != points.get(1).at(); node = node.getNext())
            if (node.getOpcode() >= 0) e.replace(new Program.Point(owner, points.get(0).method(), node));
        e.replace(points.get(1), new InsnNode(ACONST_NULL));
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
