package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** The rules that convert old saves. The client builds them all before it does anything else, and no start needs one. */
final class Fixers {
    private static final String LIBRARY = "com/mojang/datafixers/", FIXER = LIBRARY + "DataFixer", BUILDER = LIBRARY + "DataFixerBuilder";
    private static final String SCHEMA = LIBRARY + "schemas/Schema", GET = "()L" + FIXER + ";";
    private static final String FUTURE = "Ljava/util/concurrent/CompletableFuture;";

    static final Pass RULES = Edges.movable("lazy_dfu", ONE, Fixers::rules,
        (site, e) -> e.wrap(site.points().get(0), "Fixers", "build"));

    /** The game asks for the old type of everything it registers, only to complain when there is none. Nothing reads the answer. */
    static final Pass TYPES = Edges.movable("data_types", EACH, Fixers::types, (site, e) -> {
        int[] codes = {ACONST_NULL, POP, POP2};
        for (int i = 0; i < site.points().size(); i++) e.replace(site.points().get(i), new InsnNode(codes[i % codes.length]));
    });

    static final Pass CLIENT = Edges.movable("data_fixers", EACH, Fixers::client, (site, e) -> {
        for (var point : site.points()) {
            if (((MethodInsnNode) point.at()).desc.equals(GET)) e.wrap(point, "Fixers", "later", Type.getObjectType(FIXER));
            else e.wrap(point, "Fixers", "optimize");
        }
    });

    // Both entry points submit optional rewrites after the rule table is complete.
    private static List<Pass.Site> rules(Program p) {
        var sites = new ArrayList<Pass.Site>();
        for (String name : List.of("build", "buildOptimized"))
            for (var call : p.facts().calls(BUILDER, name, "(Ljava/util/concurrent/Executor;)L" + FIXER + ";"))
                sites.add(new Pass.Site(call.owner(), List.of(call), List.of()));
        return sites;
    }

    /** The fixers, the schema that comes from them and the type that comes from that. */
    private static List<Pass.Site> types(Program p) {
        var points = new ArrayList<Program.Point>();
        for (String owner : p.facts().users(FIXER, "getSchema")) for (var method : p.code(owner).methods) for (var node : method.instructions)
            if (node instanceof MethodInsnNode type && type.owner.equals(SCHEMA) && type.name.equals("getChoiceType")
                    && p.flow(owner, method).definition(type, 0) instanceof MethodInsnNode schema && schema.owner.equals(FIXER) && schema.name.equals("getSchema")
                    && p.flow(owner, method).definition(schema, 0) instanceof MethodInsnNode fixers && fixers.getOpcode() == INVOKESTATIC && fixers.desc.equals(GET))
                for (var at : List.of(fixers, schema, type)) points.add(new Program.Point(owner, method, at));
        return Edges.grouped(points);
    }

    /** The client keeps the fixers for later. Some clients also prepare the rules for their list of worlds. */
    private static List<Pass.Site> client(Program p) {
        var points = new ArrayList<Program.Point>();
        var games = p.facts().literal("Stopping!");
        for (String owner : p.facts().users(BUILDER, "<init>")) for (var method : p.code(owner).methods) {
            if ((method.access & ACC_STATIC) == 0) continue;
            for (var call : p.facts().calls(owner, method.name, method.desc))
                if (method.desc.equals(GET) && games.contains(call.owner()) && call.method().name.equals("<init>")
                    || method.desc.equals("(Ljava/util/Set;)" + FUTURE) && call.owner().equals(Startup.MAIN)) points.add(call);
        }
        return Edges.grouped(points);
    }
}
