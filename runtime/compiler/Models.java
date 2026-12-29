package axial;

import java.util.*;
import java.util.stream.Stream;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** The bakery still sees every state. Only work with a repeated answer is shared. */
final class Models {
    private static final String NAMES = "()Ljava/util/Collection;", TEXTURES = "(Ljava/util/function/Function;Ljava/util/Set;)Ljava/util/Collection;",
        STREAM = "java/util/stream/Stream", TEST = "\\(L[^;]+;Ljava/lang/String;\\)Ljava/util/function/Predicate;",
        SHARED = "(Ljava/lang/Object;Ljava/lang/Object;[Ljava/lang/Class;" + Edit.HANDLE + ")";

    /**
     * One selector serves many states, and each of them compiles its condition again. Points: that request. Symbols:
     * the requests of the game's own conditions, which only read properties.
     */
    static final Pass CONDITIONS = Edges.movable("multipart_predicates", ONE, Models::selectors, (site, e) -> {
        var point = site.points().get(0);
        var call = (MethodInsnNode) point.at();
        e.before(point, e.types(owners(site)));
        e.replace(point, new LdcInsnNode(Edit.handle(call)), Edit.helper("Models", "compile", SHARED + "Ljava/util/function/Predicate;"));
    });

    private static List<Pass.Site> selectors(Program p) {
        var sites = new ArrayList<Pass.Site>();
        for (String simple : p.facts().literal("Unknown property '")) for (String condition : p.code(simple).interfaces) {
            if (!p.game(condition)) continue;
            for (var method : p.code(condition).methods) {
                if (!method.desc.matches("\\(L[^;]+;\\)Ljava/util/function/Predicate;") || !p.declares(simple, method.name, method.desc)) continue;
                for (var call : p.facts().calls(condition, method.name, method.desc)) {
                    var use = p.flow(call).use(call.at());
                    if (use != null && use.getOpcode() == ARETURN && call.method().desc.equals(method.desc))
                        sites.add(new Pass.Site(call.owner(), List.of(call), declared(p, condition, method.name, method.desc)));
                }
            }
        }
        return sites;
    }

    private static List<Symbol> declared(Program p, String api, String name, String desc) {
        return p.facts().implementors(api).stream().filter(type -> p.declares(type, name, desc)).map(type -> new Symbol(type, name, desc)).toList();
    }

    private static List<String> owners(Pass.Site site) { return site.symbols().stream().map(Symbol::owner).toList(); }

    /**
     * A mod can replace the code of a model. Its version serves as well when it still gives the same answer each time,
     * and the edit then only names the class.
     */
    private static List<Symbol> steady(Program p, List<Symbol> own) {
        return own.stream().map(symbol -> !p.same(symbol.owner(), symbol.name() + symbol.descriptor()) && reads(p, symbol, own, new HashSet<>())
            ? new Symbol(symbol.owner(), "", "") : symbol).toList();
    }

    /** Whether a method only reads and asks. All it writes to is what it made itself. */
    static boolean reads(Program p, Symbol method, List<Symbol> own, Set<Symbol> known) {
        if (!known.add(method)) return true;
        if (!p.declares(method.owner(), method.name(), method.descriptor())) return false;
        var body = p.method(method);
        if ((body.access & ACC_NATIVE) != 0) return false;
        var flow = p.flow(method.owner(), body);
        for (var node : body.instructions) {
            int code = node.getOpcode();
            if (node instanceof InvokeDynamicInsnNode || node instanceof FieldInsnNode && code != GETFIELD || code >= IASTORE && code <= SASTORE || code == MONITORENTER) return false;
            if (!(node instanceof MethodInsnNode call)) continue;
            var asked = new Symbol(call.owner, call.name, call.desc);
            // Another model, or the function that finds one.
            if (own.stream().anyMatch(model -> model.name().equals(call.name) && model.descriptor().equals(call.desc) && (model.owner().equals(call.owner) || p.type(model.owner()).interfaces().contains(call.owner)))
                || call.owner.equals("java/util/function/Function") && call.name.equals("apply") && flow.source(call, 0).isEmpty()) continue;
            if (p.game(call.owner) ? p.type(call.owner).isInterface() || !p.facts().subclasses(call.owner).isEmpty() || !reads(p, asked, own, known) : !call.owner.matches("java/util/\\w+|(it/unimi/dsi/fastutil|com/google/common/collect)/.*")) return false;
            if (p.game(call.owner) || call.name.matches("<init>|size|isEmpty|contains|get|iterator") || code == INVOKESTATIC && call.name.matches("of|copyOf|singleton|singletonList|empty.*|new.*")) continue;
            var made = flow.definition(call, 0);
            if (!(made != null && made.getOpcode() == NEW && call.name.matches("add|addAll") || made instanceof MethodInsnNode walk && walk.name.equals("iterator") && call.name.matches("hasNext|next"))) return false;
        }
        return true;
    }

    /**
     * Every state of a block bakes all parts of its model again. The game keeps what a part consists of, so a second
     * turn asks for nothing new. Points: the part that one selector bakes. Symbols: how a part does that.
     */
    static final Pass PARTS = Edges.movable("multipart_parts", ONE, Models::parts,
        (site, e) -> e.wrap(site.points().get(0), "Models", "part", Type.getObjectType(site.symbols().get(0).owner())));

    private static List<Pass.Site> parts(Program p) {
        var sites = new ArrayList<Pass.Site>();
        for (var selector : selectors(p)) {
            var compile = selector.points().get(0).method();
            for (var use : p.facts().calls(selector.owner(), compile.name, compile.desc)) for (var node : use.method().instructions)
                if (node instanceof MethodInsnNode bake && bake.getOpcode() == INVOKEVIRTUAL && bake.desc.matches("\\(L[^;]+;Ljava/util/function/Function;L[^;]+;(L[^;]+;)?\\)L[^;]+;")
                        && p.flow(use).definition(bake, 0) instanceof MethodInsnNode part && part.owner.equals(selector.owner()) && part.desc.equals("()L" + bake.owner + ";"))
                    sites.add(new Pass.Site(use.owner(), List.of(new Program.Point(use.owner(), use.method(), bake)), List.of(Symbol.of(bake))));
        }
        return sites;
    }

    /** The bakery loads what a model names, once more for each state that shares the model. Symbols: how each model names it. */
    static final Pass DEPENDENCIES = asked("model_dependencies", "dependencies", NAMES, false);

    /** The bakery puts the textures of every state's model in one set, again for each state that shares the model. */
    static final Pass MATERIALS = asked("model_materials", "materials", TEXTURES, false);

    /** Models that turn or combine others collect the textures of those, and many share the same ones. */
    static final Pass TURNED = asked("turned_materials", "turned", TEXTURES, true);

    /** Points: every request of the bakery, or every request of a model to another. */
    private static Pass asked(String id, String helper, String desc, boolean nested) {
        return Edges.movable(id, nested ? EACH : ONE, p -> {
            var sites = new ArrayList<Pass.Site>();
            var questions = new LinkedHashSet<Symbol>();
            for (String bakery : p.facts().literal("Unable to bake model: ")) for (var method : p.code(bakery).methods) for (var node : method.instructions)
                if (node instanceof MethodInsnNode call && call.getOpcode() == INVOKEINTERFACE && call.desc.equals(desc) && p.game(call.owner)
                        && p.code(call.owner).methods.stream().anyMatch(bake -> bake.desc.contains("Ljava/util/function/Function;"))) questions.add(Symbol.of(call));
            for (var question : questions) {
                var own = declared(p, question.owner(), question.name(), desc);
                var calls = Stream.concat(Stream.of(question.owner()), nested ? own.stream().map(Symbol::owner) : Stream.of()).flatMap(type -> p.facts().calls(type, question.name(), desc).stream())
                    .filter(call -> nested == own.stream().anyMatch(symbol -> symbol.owner().equals(call.owner()))).toList();
                for (var site : Edges.grouped(calls)) sites.add(new Pass.Site(site.owner(), site.points(), steady(p, own)));
            }
            return sites;
        }, (site, e) -> site.points().forEach(point -> {
            e.before(point, e.types(owners(site)));
            e.replace(point, new LdcInsnNode(Edit.handle((MethodInsnNode) point.at())),
                Edit.helper("Models", helper, desc.replace("(", "(Ljava/lang/Object;").replace(")", "[Ljava/lang/Class;" + Edit.HANDLE + ")")));
        }));
    }

    /** The name of a state spells out all of its properties. The bakery, its result and the lookup table each ask for it. Points: every request. */
    static final Pass LOCATIONS = Edges.movable("state_locations", EACH, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (var spell : p.facts().declared("(Ljava/util/Map;)Ljava/lang/String;")) for (var named : p.facts().calls(spell.owner(), spell.name(), spell.descriptor())) {
            var name = named.method();
            if (!named.owner().equals(spell.owner()) || (name.access & ACC_STATIC) == 0 || !name.desc.matches("\\(L[^;]+;L[^;]+;\\)L[^;]+;")) continue;
            var calls = p.facts().calls(named.owner(), name.name, name.desc);
            if (calls.stream().noneMatch(call -> call.owner().equals(named.owner()) && call.method().desc.equals("(" + name.desc.substring(name.desc.indexOf(';') + 1))
                    && p.flow(call).source(call.at(), 1).isEmpty() && call.at().getNext().getOpcode() == ARETURN)) continue;
            for (var site : Edges.grouped(calls)) sites.add(new Pass.Site(site.owner(), site.points(), List.of(new Symbol(named.owner(), name.name, name.desc), spell)));
        }
        return sites;
    }, (site, e) -> site.points().forEach(call -> e.wrap(call, "Models", "location")));

    /**
     * Each variant of a block compares every state of that block. Points: the walk over the states, the test for the
     * variant and the choice between them. Symbols: how a text becomes a test.
     */
    static final Pass VARIANTS = Edges.movable("variant_states", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (var choice : p.facts().calls(STREAM, "filter", "(Ljava/util/function/Predicate;)L" + STREAM + ";")) {
            if (Stream.of(choice.method().instructions.toArray()).noneMatch(node -> node instanceof MethodInsnNode call && call.desc.matches(TEST))) continue;
            var flow = p.flow(choice);
            if (flow.definition(choice.at(), 0) instanceof MethodInsnNode walk && walk.name.equals("stream") && walk.desc.equals("()L" + STREAM + ";")
                    && flow.definition(choice.at(), 1) instanceof MethodInsnNode test && test.getOpcode() == INVOKESTATIC && p.game(test.owner) && test.desc.matches(TEST))
                sites.add(new Pass.Site(choice.owner(), Stream.of(walk, test, choice.at()).map(node -> new Program.Point(choice.owner(), choice.method(), node)).toList(),
                    List.of(Symbol.of(test))));
        }
        return sites;
    }, (site, e) -> {
        var test = site.points().get(1);
        e.replace(site.points().get(0));
        e.replace(test);
        e.replace(site.points().get(2), new LdcInsnNode(Edit.handle((MethodInsnNode) test.at())), Edit.helper("Models", "variant",
            "(Ljava/util/Collection;Ljava/lang/Object;Ljava/lang/String;" + Edit.HANDLE + ")L" + STREAM + ";"));
    });

    /** The colours of most blocks depend on none of their properties. Points: each request for the values of those properties. */
    static final Pass COLOURS = Edges.movable("state_colours", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (var values : p.facts().shaped("\\(L(?!java/)[^;]+;Ljava/util/Collection;\\)Ljava/util/List;")) {
            var group = p.facts().shaped("\\((L(?!java/)[^;]+;){2}Ljava/util/Collection;\\)L[^;]+;").stream().filter(key -> key.descriptor().endsWith(")L" + key.owner() + ";")).toList();
            if (group.stream().noneMatch(key -> key.owner().equals(values.owner())) || (p.method(values).access & ACC_STATIC) == 0) continue;
            for (var site : Edges.grouped(p.facts().calls(values.owner(), values.name(), values.descriptor()))) sites.add(new Pass.Site(site.owner(), site.points(), List.of(values)));
        }
        return sites;
    }, (site, e) -> site.points().forEach(call -> e.wrap(call, "Models", "values")));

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
            var resolve = resolver(p, p.method(new Symbol(target.getOwner(), target.getName(), target.getDesc())), root);
            var owners = resolve == null ? List.<String>of() : p.facts().implementors(root).stream()
                .filter(type -> p.declares(type, resolve.name, resolve.desc)).toList();
            if (!owners.isEmpty()) sites.add(new Pass.Site(walk.owner(), List.of(walk),
                steady(p, owners.stream().map(type -> new Symbol(type, resolve.name, resolve.desc)).toList())));
        }
        return sites;
    }, (site, e) -> {
        var walk = site.points().get(0);
        e.before(walk, e.types(site.symbols().stream().map(Symbol::owner).toList()));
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
                .member("Model.parent", Symbol.of(parent))
                .member("Model.valid", Symbol.of(valid))));
        }
        return sites;
    }, (site, e) -> e.link(site.template()));
}
