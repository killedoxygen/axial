package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** Only share the pure shape operations. Each state retains its own full cache. */
final class Geometry {
    private static final String STREAM = "java/util/stream/Stream", ANY = "(Ljava/util/function/Predicate;)Z";
    /** Shape factories by the number of coordinates they take. */
    private static final Map<Integer, String> FACTORIES = Map.of(6, "box", 5, "side", 3, "post");
    private static final Handle SUPPORT = new Handle(H_INVOKESTATIC, "axial/runtime/Geometry", "support",
        "(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;"
            + Edit.HANDLE + ")Ljava/lang/invoke/CallSite;", false);

    /** Points: the axis stream, its test and optionally both copies of the support kinds. */
    static final Pass STATES = new Edges("state_geometry", ONE, Geometry::states, (site, e) -> {
        var points = site.points();
        e.replace(points.get(0));
        e.replace(points.get(1), Edit.helper("Geometry", "any", "([Ljava/lang/Object;" + ANY.substring(1)));
        if (points.size() < 4) return;
        String array = Type.getReturnType(((MethodInsnNode) points.get(2).at()).desc).getDescriptor();
        var kinds = e.constant("axial$support", array);
        e.after(points.get(2), new InsnNode(DUP), e.put(kinds));
        e.replace(points.get(3), e.get(kinds));
    });

    static final Pass WALLS = new Edges("wall_geometry", ONE, Geometry::walls, (site, e) -> {
        for (var point : site.points()) e.wrap(point, "Geometry", operation((MethodInsnNode) point.at()));
    });

    static final Pass FACES = new Edges("face_support", EACH, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (var cache : states(p)) {
            if (cache.points().size() < 4) continue;
            for (String kind : p.facts().subclasses(((MethodInsnNode) cache.points().get(2).at()).owner)) {
                var tests = new ArrayList<Program.Point>();
                for (var method : p.code(kind).methods) for (var node : method.instructions)
                    if (node instanceof MethodInsnNode call && call.getOpcode() == INVOKESTATIC && compares(call.desc))
                        tests.add(new Program.Point(kind, method, call));
                if (tests.size() == 1) sites.add(new Pass.Site(kind, tests, List.of()));
            }
        }
        return sites;
    }, (site, e) -> {
        var test = (MethodInsnNode) site.points().get(0).at();
        e.replace(site.points().get(0), new InvokeDynamicInsnNode("support", test.desc, SUPPORT, Edit.handle(test)));
    });

    // One constructor asks whether any axis reaches outside its own shape. It can also keep a flag for
    // each support kind. The initializer already takes their number, so both reads share one array.
    private static List<Pass.Site> states(Program p) {
        var sites = new ArrayList<Pass.Site>();
        for (var any : p.facts().calls(STREAM, "anyMatch", ANY)) {
            var flow = p.flow(any);
            var stream = flow.definition(any.at(), 0);
            if (!any.method().name.equals("<init>") || !Facts.is(stream, "java/util/Arrays", "stream", "([Ljava/lang/Object;)Ljava/util/stream/Stream;")
                    || flow.use(stream) != any.at() || !(flow.definition(any.at(), 1) instanceof InvokeDynamicInsnNode test)
                    || !test.desc.equals("(L" + any.owner() + ";)Ljava/util/function/Predicate;")) continue;
            var points = new ArrayList<>(List.of(new Program.Point(any.owner(), any.method(), stream), any));
            for (var counted : kinds(p, any.owner(), "<clinit>", Set.of(ARRAYLENGTH)))
                for (var walked : kinds(p, any.owner(), "<init>", Set.of(ARRAYLENGTH, AALOAD)))
                    if (((MethodInsnNode) counted.at()).owner.equals(((MethodInsnNode) walked.at()).owner)) points.addAll(List.of(counted, walked));
            sites.add(new Pass.Site(any.owner(), points, List.of()));
        }
        return sites;
    }

    /** Fresh copies of enum constants that one method only reads. */
    private static List<Program.Point> kinds(Program p, String owner, String method, Set<Integer> reads) {
        var found = new ArrayList<Program.Point>();
        for (var body : p.code(owner).methods) for (var node : body.instructions)
            if (body.name.equals(method) && node instanceof MethodInsnNode call && call.getOpcode() == INVOKESTATIC
                    && call.desc.equals("()[L" + call.owner + ";")
                    && p.type(call.owner).parent().equals("java/lang/Enum") && !p.flow(owner, body).uses(call).isEmpty()
                    && p.flow(owner, body).uses(call).stream().allMatch(use -> reads.contains(use.getOpcode())))
                found.add(new Program.Point(owner, body, call));
        return found;
    }

    // Wall outlines come from one factory: six measures and a map of finished shapes, or two and a function.
    private static List<Pass.Site> walls(Program p) {
        var sites = new ArrayList<Pass.Site>();
        for (var factory : p.facts().declared("(FFFFFF)Ljava/util/Map;")) sites.add(wall(p, factory, 9, 0, 3));
        for (var factory : p.facts().declared("(FF)Ljava/util/function/Function;")) sites.add(wall(p, factory, 3, 2, 1));
        sites.removeIf(Objects::isNull);
        return sites;
    }

    private static Pass.Site wall(Program p, Names.Symbol factory, int boxes, int turns, int joins) {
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

    private static boolean compares(String desc) {
        var arguments = Type.getArgumentTypes(desc);
        return desc.endsWith(")Z") && arguments.length == 3 && arguments[0].getSort() == Type.OBJECT && arguments[0].equals(arguments[1])
            && arguments[2].getSort() == Type.OBJECT;
    }
}
