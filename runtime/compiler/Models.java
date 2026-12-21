package axial;

import java.util.*;
import java.util.stream.Stream;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Pass.Cardinality.ONE;
import static org.objectweb.asm.Opcodes.*;

/** The bakery still sees every state. Only work with a repeated answer is shared. */
final class Models {
    private static final String PREDICATE = ")Ljava/util/function/Predicate;";

    /** One selector serves many states. The simple condition compiles to a pure property test. */
    static final Pass CONDITIONS = Edges.movable("multipart_predicates", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (String simple : p.facts().literal("Unknown property '")) for (String condition : p.code(simple).interfaces) {
            if (!p.game(condition)) continue;
            for (var method : p.code(condition).methods) {
                if (!method.desc.matches("\\(L[^;]+;\\)Ljava/util/function/Predicate;") || !p.declares(simple, method.name, method.desc)) continue;
                for (var call : p.facts().calls(condition, method.name, method.desc)) {
                    var use = p.flow(call).use(call.at());
                    if (use != null && use.getOpcode() == ARETURN && call.method().desc.equals(method.desc))
                        sites.add(new Pass.Site(call.owner(), List.of(call), List.of(new Names.Symbol(simple, method.name, method.desc))));
                }
            }
        }
        return sites;
    }, (site, e) -> e.wrap(site.points().get(0), "Models", "compile", Type.getObjectType(site.symbols().get(0).owner())));

    /** Points: the walk over every state's root. Symbols: the resolver that each of the game's own roots declares. */
    static final Pass ROOTS = Edges.movable("model_roots", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (var walk : p.facts().calls("java/util/Collection", "forEach", "(Ljava/util/function/Consumer;)V")) {
            var flow = p.flow(walk);
            if (!Facts.is(flow.definition(walk.at(), 0), "java/util/Map", "values", "()Ljava/util/Collection;")
                    || !(flow.definition(walk.at(), 1) instanceof InvokeDynamicInsnNode action)) continue;
            String root = ((Type) action.bsmArgs[2]).getArgumentTypes()[0].getInternalName();
            var target = (Handle) action.bsmArgs[1];
            if (!p.game(root) || !p.type(root).isInterface() || !p.game(target.getOwner()) || p.type(target.getOwner()).isInterface()) continue;
            var resolve = resolver(p, p.method(new Names.Symbol(target.getOwner(), target.getName(), target.getDesc())), root);
            var owners = resolve == null ? List.<String>of() : p.facts().implementors(root).stream()
                .filter(type -> p.declares(type, resolve.name, resolve.desc)).toList();
            if (!owners.isEmpty()) sites.add(new Pass.Site(walk.owner(), List.of(walk),
                owners.stream().map(type -> new Names.Symbol(type, resolve.name, resolve.desc)).toList()));
        }
        return sites;
    }, (site, e) -> {
        var walk = site.points().get(0);
        e.before(walk, e.types(site.symbols().stream().map(Names.Symbol::owner).toList()));
        e.replace(walk, Edit.helper("Models", "roots", "(Ljava/util/Collection;Ljava/util/function/Consumer;[Ljava/lang/Class;)V"));
    });

    // The walk hands each root nothing but a function that finds other models.
    private static MethodInsnNode resolver(Program p, MethodNode action, String root) {
        for (var node : action.instructions)
            if (node instanceof MethodInsnNode call && call.getOpcode() == INVOKEINTERFACE && call.desc.matches("\\(L[^;]+;\\)V")
                    && (call.owner.equals(root) || p.type(root).interfaces().contains(call.owner))) return call;
        return null;
    }

    /** The game marks a model valid once its parent is, and walks the list again until nothing changes. */
    static final Pass PARENTS = new Edges("parent_chains", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (var method : p.facts().declared("(Ljava/util/List;)V")) {
            var body = p.method(method);
            var nodes = Stream.of(body.instructions.toArray()).toList();
            var fields = nodes.stream().filter(FieldInsnNode.class::isInstance).map(FieldInsnNode.class::cast).toList();
            if ((body.access & ACC_STATIC) == 0 || fields.size() != 3
                    || nodes.stream().noneMatch(node -> Facts.is(node, "java/util/Iterator", "remove", "()V"))) continue;
            var parent = fields.get(0);
            var valid = fields.get(1);
            var mark = fields.get(2);
            if (!parent.desc.equals("L" + parent.owner + ";") || !valid.owner.equals(parent.owner) || !valid.desc.equals("Z")
                    || valid.getOpcode() != GETFIELD || mark.getOpcode() != PUTFIELD || !mark.name.equals(valid.name)) continue;
            sites.add(new Pass.Site(method.owner(), List.of(), List.of(), new Template(p, method.owner(), "Parents")
                .type("Model", parent.owner).member("propagateValidity", method)
                .member("Model.parent", new Names.Symbol(parent.owner, parent.name, parent.desc))
                .member("Model.valid", new Names.Symbol(valid.owner, valid.name, valid.desc))));
        }
        return sites;
    }, (site, e) -> e.link(site.template()));
}
