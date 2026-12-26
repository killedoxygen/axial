package axial;

import java.util.*;
import java.util.stream.Stream;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Facts.unique;
import static org.objectweb.asm.Opcodes.*;

/** The first resource reload: the call that starts it, the method that runs it and its instance. */
record Reload(Program.Point start, Symbol run, Symbol done) {
    static final String FUTURE = "Ljava/util/concurrent/CompletableFuture;";
    private static final String EXECUTOR = "Ljava/util/concurrent/Executor;";
    /** A listener gets threads for its preparation and the thread of the game for the rest. */
    private static final String RUN = "\\((L[^;]+;)+\\Q" + EXECUTOR + "\\E(L[^;]+;)?\\Q" + EXECUTOR + ")" + FUTURE + "\\E";

    /** Whatever the first reload keeps ends with it. */
    static final Pass LIFETIME = new Edges("first_reload", Pass.Cardinality.ONE, p -> {
        var reload = find(p);
        var run = p.method(reload.run);
        var points = new ArrayList<>(List.of(new Program.Point(reload.run.owner(), run, Flow.entry(run))));
        for (var node : run.instructions) if (node.getOpcode() == ARETURN) points.add(new Program.Point(reload.run.owner(), run, node));
        return List.of(new Pass.Site(reload.run.owner(), points, List.of(reload.done)));
    }, (site, e) -> {
        var ends = site.points().subList(1, site.points().size());
        e.enter(site.points().get(0), Edit.helper("Preparation", "start", "()V"));
        for (var end : ends)
            e.before(end, new InsnNode(DUP), e.call(site.symbols().get(0)), Edit.helper("Preparation", "finishWith", "(" + FUTURE + ")V"));
        e.movable(ends);
    });

    static final Pass ORDER = order(false);
    /** A game with a loader keeps its own order. Its models only wait until all mods are set up. */
    static final Pass MODS = order(true);

    /**
     * Points: the threads that a reload hands to a listener, then that listener. Symbols: the one that loads the models.
     * With mods, one more site is where a barrier holds a listener that is prepared, with the field of that listener.
     */
    private static Pass order(boolean mods) { return new Edges("model_priority", Pass.Cardinality.EACH, p -> {
        var sites = new ArrayList<Pass.Site>();
        listeners(p).forEach((run, models) -> {
            var arguments = List.of(Type.getArgumentTypes(run.descriptor()));
            for (var call : p.facts().calls(run.owner(), run.name(), run.descriptor())) {
                // A listener can hand its own threads on to another one.
                if (listens(p, call.owner(), run.owner())) continue;
                VarInsnNode given = null;
                var node = call.at();
                int left = arguments.size() + 1;
                for (; left > 0 && (node = node.getPrevious()) != null; ) if (node.getOpcode() >= 0) {
                    // Each operand comes from one instruction.
                    if (!(node instanceof VarInsnNode load && load.getOpcode() == ALOAD || node.getOpcode() == GETSTATIC)) break;
                    if (--left == arguments.indexOf(Type.getType(EXECUTOR)) + 1 && node instanceof VarInsnNode threads) given = threads;
                }
                if (left == 0 && given != null && node instanceof VarInsnNode listener) sites.add(new Pass.Site(call.owner(),
                    List.of(new Program.Point(call.owner(), call.method(), given), new Program.Point(call.owner(), call.method(), listener)), List.of(new Symbol(models, "", ""))));
            }
        });
        if (!mods) return sites;
        var held = new ArrayList<Pass.Site>();
        for (String listener : new TreeSet<>(listeners(p).keySet().stream().map(Symbol::owner).toList())) held.addAll(holds(p, listener));
        if (sites.isEmpty() || held.isEmpty()) return List.of();
        sites.addAll(held);
        return sites;
    }, (site, e) -> {
        var given = site.points().get(0);
        e.movable(List.of(given));
        if (site.points().size() == 1) {
            var listener = site.symbols().get(0);
            e.before(given, new VarInsnNode(ALOAD, 0), new FieldInsnNode(GETFIELD, listener.owner(), listener.name(), listener.descriptor()),
                Edit.helper("Setup", "prepared", "(Ljava/lang/Object;)V"));
            return;
        }
        e.after(given, new VarInsnNode(ALOAD, ((VarInsnNode) site.points().get(1).at()).var), new LdcInsnNode(Type.getObjectType(site.symbols().get(0).owner())),
            Edit.helper(mods ? "Setup" : "Order", "threads", "(" + EXECUTOR + "Ljava/lang/Object;Ljava/lang/Class;)" + EXECUTOR));
    }); }

    /** Where a barrier holds a prepared listener until all others are ready. */
    private static List<Pass.Site> holds(Program p, String listener) {
        var sites = new ArrayList<Pass.Site>();
        for (var hold : p.facts().calls("java/util/concurrent/CompletableFuture", "thenCombine", "(Ljava/util/concurrent/CompletionStage;Ljava/util/function/BiFunction;)" + FUTURE))
            if (hold.method().desc.equals("(Ljava/lang/Object;)" + FUTURE)) for (var field : p.code(hold.owner()).fields) if (field.desc.equals("L" + listener + ";"))
                sites.add(new Pass.Site(hold.owner(), List.of(hold), List.of(new Symbol(hold.owner(), field.name, field.desc))));
        return sites;
    }

    /**
     * Texts, sounds, fonts and shaders need nothing from another listener of the game. Newer fonts do: they show
     * pictures from the atlases. A mod can rely on the place of any of them, so only a game without a loader gets this.
     * Points: where a barrier holds a listener. Symbols: the listener that it has, then these.
     */
    static final Pass ALONE = Edges.movable("reload_barrier", Pass.Cardinality.ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (String listener : new TreeSet<>(listeners(p).keySet().stream().map(Symbol::owner).toList())) {
            var alone = new ArrayList<Symbol>();
            for (var text : List.of("Unable to parse language metadata section of resourcepack: {}", "sounds.json", "font", "rendertype_solid", "shaders"))
                for (String type : p.facts().literal(text)) if (listens(p, type, listener) && known(p, type, listener) < 2
                    && p.code(type).methods.stream().anyMatch(method -> Facts.mentions(method, text)))
                    // It can be an inner class that no other class may name.
                    alone.add(new Symbol(type.replaceFirst("\\$.*", ""), "", ""));
            for (var hold : holds(p, listener))
                sites.add(new Pass.Site(hold.owner(), hold.points(), Stream.concat(hold.symbols().stream(), alone.stream()).toList()));
        }
        return sites;
    }, (site, e) -> {
        var listener = site.symbols().get(0);
        var alone = site.symbols().subList(1, site.symbols().size()).stream().map(Symbol::owner).distinct().toList();
        e.before(site.points().get(0), new VarInsnNode(ALOAD, 0), new FieldInsnNode(GETFIELD, listener.owner(), listener.name(), listener.descriptor()));
        e.before(site.points().get(0), e.types(alone));
        e.replace(site.points().get(0), Edit.helper("Order", "hold", "(" + FUTURE + "Ljava/util/concurrent/CompletionStage;Ljava/util/function/BiFunction;Ljava/lang/Object;[Ljava/lang/Class;)" + FUTURE));
    });

    /** Points: where the listener that loads the models starts the images of all atlases, which end as one future each. */
    static final Pass IMAGES = Edges.movable("atlas_priority", Pass.Cardinality.ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (String models : new TreeSet<>(listeners(p).values())) for (var method : p.code(models).methods) if (method.desc.matches(RUN))
            for (var node : method.instructions)
                if (node instanceof MethodInsnNode call && p.game(call.owner) && !call.owner.equals(models) && call.desc.endsWith(EXECUTOR + ")Ljava/util/Map;"))
                    sites.add(new Pass.Site(models, List.of(new Program.Point(models, method, call)), List.of()));
        return sites;
    }, (site, e) -> e.before(site.points().get(0), Edit.helper("Order", "images", "(" + EXECUTOR + ")" + EXECUTOR)));

    /** How a listener starts, with the only one that loads the models. */
    private static Map<Symbol, String> listeners(Program p) {
        var found = new LinkedHashMap<Symbol, String>();
        for (var run : p.facts().shaped(RUN)) {
            var models = p.type(run.owner()).isInterface() ? models(p, run.owner()) : null;
            if (models != null) found.put(run, models);
        }
        return found;
    }

    /** Points: the method that waits before the next frame. */
    static final Pass FRAMES = new Edges("reload_frames", Pass.Cardinality.ONE, p -> p.facts().calls("org/lwjgl/glfw/GLFW", "glfwWaitEventsTimeout", "(D)V").stream()
        .filter(wait -> wait.method().desc.equals("(I)V") && (wait.method().access & ACC_STATIC) != 0)
        .map(wait -> new Pass.Site(wait.owner(), List.of(new Program.Point(wait.owner(), wait.method(), Flow.entry(wait.method()))), List.of())).toList(), (site, e) -> {
        var game = new LabelNode();
        e.enter(site.points().get(0), new VarInsnNode(ILOAD, 0), Edit.helper("Order", "pause", "(I)Z"), new JumpInsnNode(IFEQ, game), new InsnNode(RETURN), game);
    });

    /** The only listener that has the states of all blocks read, itself or through what it creates. */
    private static String models(Program p, String listener) {
        var readers = new TreeSet<>(p.facts().literal("blockstates"));
        for (int steps = 0; steps < 3 && !readers.isEmpty(); steps++) {
            var listeners = readers.stream().filter(type -> listens(p, type, listener)).toList();
            if (!listeners.isEmpty()) return listeners.size() == 1 ? listeners.get(0) : null;
            var users = new TreeSet<String>();
            for (String reader : readers) {
                for (var method : p.code(reader).methods)
                    if (method.name.equals("<init>") || method.desc.endsWith(FUTURE)) users.addAll(p.facts().users(reader, method.name));
                // A loader of mods creates its own kind.
                for (var result : p.facts().shaped(".*\\)\\QL" + reader + ";\\E")) users.add(result.owner());
            }
            readers = users;
        }
        return null;
    }

    /** How many other listeners it has. The one that every kind can have is the owner of all textures, which only takes theirs. */
    private static long known(Program p, String type, String listener) {
        return p.code(type).fields.stream().map(field -> Type.getType(field.desc)).filter(kind -> kind.getSort() == Type.OBJECT && p.game(kind.getInternalName())
            && listens(p, kind.getInternalName(), listener)).distinct().count();
    }

    private static boolean listens(Program p, String type, String listener) {
        for (var at = p.type(type); at != null; at = p.game(at.parent()) ? p.type(at.parent()) : null)
            if (at.interfaces().stream().anyMatch(api -> api.equals(listener) || p.game(api) && p.type(api).interfaces().contains(listener))) return true;
        return false;
    }

    static Reload find(Program p) { return p.role(Reload.class, Reload::match); }

    String instance() { return done.owner(); }

    static boolean asynchronous(Program p) { return !p.facts().declared("(" + EXECUTOR.repeat(2) + FUTURE).isEmpty(); }

    // Later reloads answer with a future. Only the game itself starts one without a result.
    private static Reload match(Program p) {
        var facts = p.facts();
        var starts = new ArrayList<Program.Point>();
        for (var factory : facts.declared("(" + EXECUTOR.repeat(2) + FUTURE))
            if (Type.getReturnType(factory.descriptor()).getSort() == Type.OBJECT)
                for (var call : facts.calls(factory.owner(), factory.name(), factory.descriptor()))
                    if (call.method().desc.endsWith(")V")) starts.add(call);
        var start = unique(starts, call -> true, "reload");
        var call = (MethodInsnNode) start.at();
        String owner = call.owner;
        if (p.type(owner).isInterface()) owner = unique(facts.implementors(owner),
            type -> p.declares(type, call.name, call.desc), "reload");
        String instance = Type.getReturnType(call.desc).getInternalName();
        var done = unique(p.methods(instance), m -> m.desc.equals("()" + FUTURE), "reload");
        return new Reload(start, new Symbol(owner, call.name, call.desc), new Symbol(instance, done.name, done.desc));
    }
}
