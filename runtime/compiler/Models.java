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

    private static final String MAP = "java/util/Map", COPY = "java/util/IdentityHashMap", EACH_KEY = "(Ljava/util/function/Consumer;)V", EACH_PAIR = "(Ljava/util/function/BiConsumer;)V",
        THREADS = "(Ljava/util/Map;Ljava/util/function/BiFunction;Ljava/util/concurrent/Executor;)Ljava/util/concurrent/CompletableFuture;";

    /**
     * The bakery makes a model for every name and every state, and a game shows few of them. Points: where a block of
     * code runs for each name or state, and where the table begins that it fills. Symbols: that table, when it is a field.
     * Whoever asks makes the model, often a thread that builds the land. Mods only know that from games that make their
     * models beside the first thread, and those collect what the models miss.
     */
    static final Pass DEMAND = Edges.movable("models_on_demand", EACH, p -> {
        if (missed(p).isEmpty() || steps(p).isEmpty()) return List.of();
        var blocks = new LinkedHashSet<>(bakes(p));
        for (var site : LOCATIONS.match(p)) for (var named : site.points()) {
            blocks.add(new Symbol(named.owner(), named.method().name, named.method().desc));
            for (var use : p.facts().calls(named.owner(), named.method().name, named.method().desc)) blocks.add(new Symbol(use.owner(), use.method().name, use.method().desc));
        }
        return blocks.stream().map(block -> demand(p, block)).filter(Objects::nonNull).toList();
    }, (site, e) -> {
        var begin = site.points().get(1);
        var table = Edit.helper("Baked", "table", "(L" + MAP + ";)L" + MAP + ";");
        if (site.symbols().isEmpty()) {
            e.after(begin, table);
            each(site.points().get(0), e, new VarInsnNode(ALOAD, ((VarInsnNode) begin.at().getNext()).var));
        } else {
            e.before(begin, table);
            each(site.points().get(0), e, new VarInsnNode(ALOAD, 0), e.get(site.symbols().get(0)));
        }
    });

    private static void each(Program.Point point, Edit e, AbstractInsnNode... table) {
        var call = (MethodInsnNode) point.at();
        e.before(point, table);
        e.replace(point, Edit.helper("Baked", "each", "(L" + (call.desc.equals(EACH_PAIR) ? MAP : "java/util/Collection") + ";" + call.desc.substring(1, call.desc.length() - 2) + "L" + MAP + ";)V"));
    }

    /** Newer games make the models of all states on all threads. Points: the call that does it. */
    static final Pass THREADED = Edges.movable("models_on_demand_threaded", ONE, p -> steps(p).isEmpty() ? List.of() : bakes(p).stream().flatMap(block -> uses(p, block)).filter(use -> use.at() instanceof MethodInsnNode call
        && call.getOpcode() == INVOKESTATIC && call.desc.equals(THREADS)).map(use -> new Pass.Site(use.owner(), List.of(use), List.of())).toList(),
        (site, e) -> e.replace(site.points().get(0), Edit.helper("Baked", "each", THREADS)));

    /** They copy that table and then look for states without a model. Points: where the look runs for each state and the three instructions of the copy. */
    static final Pass COPIED = Edges.movable("models_on_demand_copied", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        if (!THREADED.match(p).isEmpty()) for (String owner : p.facts().literal("Missing model for variant: ")) for (var block : p.code(owner).methods)
            uses(p, new Symbol(owner, block.name, block.desc)).filter(use -> Facts.is(use.at(), "com/google/common/collect/ImmutableList", "forEach", EACH_KEY)).forEach(use -> {
                for (var node : use.method().instructions) if (Facts.is(node, COPY, "<init>", "(L" + MAP + ";)V") && node.getPrevious() instanceof VarInsnNode && p.flow(use).source(node, 1).isEmpty()) {
                    var made = p.flow(use).definition(node, 0);
                    sites.add(new Pass.Site(owner, Stream.of(use.at(), made, made.getNext(), node).map(at -> new Program.Point(owner, use.method(), at)).toList(), List.of()));
                }
            });
        return sites;
    }, (site, e) -> {
        var copy = site.points().get(3);
        each(site.points().get(0), e, new VarInsnNode(ALOAD, ((VarInsnNode) copy.at().getPrevious()).var));
        e.replace(site.points().get(1));
        e.replace(site.points().get(2));
        e.replace(copy, Edit.helper("Baked", "copy", "(L" + MAP + ";)L" + MAP + ";"));
    });

    /** The blocks that make one model of a name or state. */
    private static List<Symbol> bakes(Program p) {
        return p.facts().literal("Unable to bake model: ").stream().flatMap(bakery -> p.code(bakery).methods.stream().filter(method -> Stream.of(method.instructions.toArray())
            .anyMatch(node -> node instanceof LdcInsnNode text && text.cst instanceof String name && name.startsWith("Unable to bake model: "))).map(method -> new Symbol(bakery, method.name, method.desc))).toList();
    }

    /** Who receives this block. Points: the calls. */
    private static Stream<Program.Point> uses(Program p, Symbol block) {
        return p.code(block.owner()).methods.stream().flatMap(method -> actions(method, block).map(action -> new Program.Point(block.owner(), method, p.flow(block.owner(), method).use(action))));
    }

    private static Stream<InvokeDynamicInsnNode> actions(MethodNode method, Symbol block) {
        return Stream.of(method.instructions.toArray()).filter(InvokeDynamicInsnNode.class::isInstance).map(InvokeDynamicInsnNode.class::cast).filter(action -> action.bsmArgs.length > 1
            && action.bsmArgs[1] instanceof Handle target && block.equals(new Symbol(target.getOwner(), target.getName(), target.getDesc())));
    }

    /** Where this block runs for each of many keys, if all it does is to put what it makes for a key into one table. */
    private static Pass.Site demand(Program p, Symbol block) {
        var body = p.method(block);
        var puts = Stream.of(body.instructions.toArray()).filter(node -> Facts.is(node, MAP, "put", "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;")).toList();
        if (puts.size() != 1 || !body.desc.endsWith(")V") || !(p.flow(block.owner(), body).start(puts.get(0)) instanceof VarInsnNode table)
                || !p.flow(block.owner(), body).source(puts.get(0), 1).isEmpty()) return null;
        for (var each : uses(p, block).toList()) {
            if (!(each.at() instanceof MethodInsnNode call) || !call.name.equals("forEach") || !call.desc.equals(EACH_KEY) && !call.desc.equals(EACH_PAIR)) continue;
            // The block belongs to the object that holds the table, or it received a table that this method has just made.
            boolean fixed = (body.access & ACC_STATIC) != 0;
            if (!fixed && table.var == 0) {
                if (!(table.getNext() instanceof FieldInsnNode field) || field.getOpcode() != GETFIELD || !field.owner.equals(block.owner())) return null;
                var stores = p.code(block.owner()).methods.stream().flatMap(own -> Stream.of(own.instructions.toArray()).filter(put -> put.getOpcode() == PUTFIELD
                    && Symbol.of(put).equals(Symbol.of(field))).map(put -> new Program.Point(block.owner(), own, put))).toList();
                return stores.size() == 1 && stores.get(0).method().name.equals("<init>") ? new Pass.Site(block.owner(), List.of(each, stores.get(0)), List.of(Symbol.of(field))) : null;
            }
            int captured = 0;
            for (int slot = fixed ? 0 : 1; slot < table.var; captured++) slot += Type.getArgumentTypes(body.desc)[captured].getSize();
            var flow = p.flow(each);
            var made = flow.definition(actions(each.method(), block).findFirst().orElseThrow(), fixed ? captured : captured + 1);
            for (var begin : each.method().instructions) if (made != null && made.getOpcode() == NEW && begin instanceof MethodInsnNode init && init.name.equals("<init>")
                    && flow.definition(init, 0) == made && init.getNext().getOpcode() == ASTORE)
                return new Pass.Site(block.owner(), List.of(each, new Program.Point(block.owner(), each.method(), init)), List.of());
        }
        return null;
    }

    /** The game lists the textures that its models miss once all of them are made. Points: each such list. */
    static final Pass MISSING = Edges.movable("missing_textures", ONE, p -> DEMAND.match(p).isEmpty() && THREADED.match(p).isEmpty() ? List.of() : missed(p),
        (site, e) -> site.points().forEach(list -> e.replace(list, Edit.helper("Baked", "missing", "(L" + MAP + ";" + EACH_PAIR.substring(1)))));

    /** Points: where a reload gives the thread of the game to a listener, which finishes with it. */
    static final Pass STEPS = Edges.movable("reload_steps", EACH, p -> DEMAND.match(p).isEmpty() && THREADED.match(p).isEmpty() ? List.of() : steps(p),
        (site, e) -> e.before(site.points().get(0), Edit.helper("Baked", "steps", "(" + Reload.EXECUTOR + ")" + Reload.EXECUTOR)));

    private static List<Pass.Site> steps(Program p) {
        return Reload.listeners(p).keySet().stream().flatMap(run -> p.facts().calls(run.owner(), run.name(), run.descriptor()).stream().filter(call -> !Reload.listens(p, call.owner(), run.owner())))
            .filter(call -> call.at().getPrevious() instanceof VarInsnNode).map(call -> new Pass.Site(call.owner(), List.of(call), List.of())).toList();
    }

    private static List<Pass.Site> missed(Program p) {
        return Edges.grouped(p.facts().literal("Missing textures in model ").stream().flatMap(owner -> p.facts().calls(MAP, "forEach", EACH_PAIR).stream().filter(call -> call.owner().equals(owner)
            && Facts.is(p.flow(call).definition(call.at(), 0), "com/google/common/collect/Multimap", "asMap", "()L" + MAP + ";"))).toList());
    }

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
