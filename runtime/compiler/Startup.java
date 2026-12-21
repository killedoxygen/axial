package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** Work that another thread can take from the entry point without a visible difference. */
final class Startup {
    static final String MAIN = "net/minecraft/client/main/Main", ENTRY = "main([Ljava/lang/String;)V";
    /** The composed client carries its class order here. A loader defines classes itself and has none. */
    static final String CLASSES = "axial/runtime/startup";
    private static final int SETTLED = 4;
    private static final String REPORT = "Don't panic!";

    static final Pass DEFINITIONS = new Edges("startup", ONE, p -> entry(p).stream().map(method ->
        new Pass.Site(MAIN, List.of(new Program.Point(MAIN, method, Flow.entry(method))), List.of())).toList(),
        (site, e) -> e.enter(site.points().get(0), Edit.helper("Startup", "begin", "()V")));

    /** Shape caches only live while the registries start. */
    static final Pass REGISTRIES = Edges.movable("registries", EACH, Startup::registries,
        (site, e) -> site.points().forEach(point -> e.wrap(point, "Geometry", "bootstrap")));

    private static final String BRIDGE_PACKAGE = "ca/weblite/objc/", MESSAGES = BRIDGE_PACKAGE + "Runtime", LOADER = BRIDGE_PACKAGE + "RuntimeUtils";

    /** Native code is outside every proof here. This archive was read: loading it sends no message to AppKit. */
    static final Pass BRIDGE = bridge("77e34a13bccffc6c8b1a0e3ed46ddb0ea7dd56f2104ecdfacaaec9e4054ac332");

    /** The library that a macOS window needs loads beside the registries. Every message stays where the game sends it. */
    static Pass bridge(String reviewed) {
        return Edges.movable("window_bridge", EACH, p -> bridge(p, reviewed), (site, e) -> site.points().forEach(point -> {
            if (site.owner().equals(MAIN)) e.before(point, Edit.tell("Startup", "bridge", Type.getObjectType(MAIN), site.proof().id(), dotted(MESSAGES), dotted(LOADER)));
            else e.before(point, Edit.helper("Startup", "bridged", "()V"));
        }));
    }

    /** The proof covers the installed classes. Under a loader both helpers only repeat the original order, so they can move. */
    static final Pass LIBRARIES = Edges.movable("libraries", ONE, Startup::libraries, (site, e) -> {
        var symbols = site.symbols();
        var points = site.points();
        boolean report = points.size() == 3;
        String shared = names(symbols.subList(2, symbols.size() - (report ? 1 : 0))), types = names(symbols.subList(0, 2));
        if (report) {
            var preload = symbols.get(symbols.size() - 1);
            e.wrap(points.get(0), "Startup", "load", shared, types,
                new Handle(H_INVOKESTATIC, preload.owner(), preload.name(), preload.descriptor(), false));
            e.wrap(points.get(2), "Startup", "report");
        } else e.wrap(points.get(0), "Startup", "load", shared, types);
        e.before(points.get(1), Edit.helper("Startup", "check", "()V"));
    });

    /** The fixers warm up in idle time. A client that loads its resources in place is idle as soon as its start returns. */
    static final Pass IDLE = new Edges("idle", ONE, p -> Edges.LAZY_DFU.match(p).isEmpty() || Reload.asynchronous(p) ? List.of() : started(p),
        (site, e) -> e.after(site.points().get(0), Edit.helper("Fixers", "resume", "()V")));

    private static List<Pass.Site> started(Program p) {
        var sites = new ArrayList<Pass.Site>();
        for (String type : p.facts().literal("Initializing game")) for (var method : p.code(type).methods) for (var block : method.tryCatchBlocks)
            if (block.handler != null) for (var node : method.instructions)
                if (node instanceof LdcInsnNode text && text.cst.equals("Initializing game") && p.flow(type, method).dominates(block.handler, node))
                    for (var call = block.start.getNext(); call != block.end; call = call.getNext())
                        if (call instanceof MethodInsnNode start && start.owner.equals(type) && start.desc.equals("()V"))
                            sites.add(new Pass.Site(type, List.of(new Program.Point(type, method, call)), List.of()));
        return sites;
    }

    private static String dotted(String type) { return type.replace('/', '.'); }

    private static String names(List<Names.Symbol> types) {
        return String.join(",", types.stream().map(type -> type.owner().replace('/', '.')).toList());
    }

    private static Optional<MethodNode> entry(Program p) {
        return p.contains(MAIN) ? p.code(MAIN).methods.stream().filter(m -> (m.name + m.desc).equals(ENTRY)).findFirst() : Optional.empty();
    }

    private static List<Pass.Site> registries(Program p) {
        var facts = p.facts();
        var games = facts.literal("Stopping!");
        var sites = new ArrayList<Pass.Site>();
        for (String type : facts.literal("Unable to load registries")) for (var method : p.code(type).methods) {
            if ((method.access & (ACC_PUBLIC | ACC_STATIC)) != (ACC_PUBLIC | ACC_STATIC) || !method.desc.equals("()V")
                    || !Facts.mentions(method, "Unable to load registries")) continue;
            var calls = new LinkedHashMap<String, List<Program.Point>>();
            for (var call : facts.calls(type, method.name, method.desc))
                if (call.owner().equals(MAIN) || games.contains(call.owner()))
                    calls.computeIfAbsent(call.owner(), n -> new ArrayList<>()).add(call);
            calls.forEach((owner, points) -> sites.add(new Pass.Site(owner, points, List.of())));
        }
        return sites;
    }

    /** The step that comes first on the entry thread: the call itself, or the lambda that a loader hands to another thread. */
    private static Program.Point started(Program p, Program.Point registries) {
        for (var method : p.code(MAIN).methods) for (var node : method.instructions)
            if (node instanceof InvokeDynamicInsnNode link) for (Object argument : link.bsmArgs)
                if (argument instanceof Handle handle && handle.getOwner().equals(MAIN) && handle.getName().equals(registries.method().name)
                        && handle.getDesc().equals(registries.method().desc)) return new Program.Point(MAIN, method, link);
        return registries;
    }

    /**
     * Only a client that uses the bridge for every window gains from loading it early. The library that sends
     * messages starts on the entry thread, because its own initializers form cycles. What is left must wait for nothing.
     */
    private static List<Pass.Site> bridge(Program p, String reviewed) {
        if (!reviewed.equals(p.archive(LOADER)) || p.facts().users(BRIDGE_PACKAGE + "Client", "getInstance").isEmpty()) return List.of();
        var start = registries(p).stream().filter(site -> site.owner().equals(MAIN) && site.points().size() == 1)
            .map(site -> started(p, site.points().get(0))).findFirst();
        var overlap = new Overlap(p);
        if (start.isEmpty() || overlap.settle(List.of(MESSAGES), new Overlap.Method(LOADER, "<clinit>()V")).isEmpty()
                || !overlap.isolated(LOADER)) return List.of();
        var sites = new ArrayList<Pass.Site>();
        var types = overlap.types;
        types.addAll(p.peers(LOADER));
        sites.add(new Pass.Site(MAIN, List.of(start.get()), List.of(), null, new Pass.Proof("window_bridge", types)));
        for (String owner : p.facts().users(BRIDGE_PACKAGE)) {
            // An object of the bridge comes from its constructor or from one of these calls.
            var uses = new ArrayList<Program.Point>();
            for (var method : p.code(owner).methods) for (var node : method.instructions)
                if (node instanceof MethodInsnNode call && call.owner.startsWith(BRIDGE_PACKAGE)
                        && (call.getOpcode() == INVOKESTATIC || call.name.equals("<init>"))) uses.add(new Program.Point(owner, method, call));
            if (uses.isEmpty()) continue;
            types.add(owner);
            sites.add(new Pass.Site(owner, uses, List.of()));
        }
        return sites;
    }

    /**
     * The client loads its native libraries before it first touches the data fixers. Their initializers
     * move to another thread only when the two regions can neither block nor observe each other. The
     * unused crash report that loads the reporting classes gets a third thread when it shares nothing with either.
     */
    private static List<Pass.Site> libraries(Program p) {
        var entry = entry(p).orElse(null);
        if (entry == null) return List.of();
        var system = p.facts().users("org/lwjgl/system/Library", "initialize");
        var reports = p.facts().literal(REPORT);
        var builders = p.facts().users("com/mojang/datafixers/DataFixerBuilder", "<init>");
        var flow = p.flow(MAIN, entry);
        MethodInsnNode load = null, optimize = null, report = null;
        FieldInsnNode types = null;
        for (var node : entry.instructions) {
            if (node instanceof MethodInsnNode call && call.getOpcode() == INVOKESTATIC && call.desc.equals("()V")
                    && system.contains(call.owner) && load == null) load = call;
            if (node instanceof MethodInsnNode call && call.getOpcode() == INVOKESTATIC && builders.contains(call.owner)
                    && call.desc.startsWith("(Ljava/util/Set;)") && flow.definition(call, 0) instanceof FieldInsnNode field
                    && field.getOpcode() == GETSTATIC) {
                optimize = call;
                types = field;
            }
            if (node instanceof MethodInsnNode call && call.getOpcode() == INVOKESTATIC && call.desc.equals("()V") && reports.contains(call.owner)
                    && load != null && report == null && flow.dominates(load, call)
                    && p.code(call.owner).methods.stream().anyMatch(m -> m.name.equals(call.name) && m.desc.equals(call.desc)
                        && (m.access & ACC_PUBLIC) != 0 && Facts.mentions(m, REPORT))) report = call;
        }
        if (load == null || types == null || !flow.dominates(load, types)) return List.of();
        var symbols = new ArrayList<>(List.of(initializer(types.owner), initializer(optimize.owner)));
        var libraries = new Overlap.Method(load.owner, load.name + load.desc);
        var fixers = symbols.stream().map(type -> new Overlap.Method(type.owner(), type.name() + type.descriptor())).toArray(Overlap.Method[]::new);
        var overlap = new Overlap(p);
        overlap.after(MAIN, entry, load);
        // Start the shared part first when the second region certainly begins with it.
        while (true) {
            var conflict = overlap.conflict(libraries, fixers);
            if (conflict.isEmpty()) break;
            var shared = overlap.settle(conflict.get(), fixers);
            if (symbols.size() == 2 + SETTLED || shared.isEmpty()) return List.of();
            symbols.add(initializer(shared.get()));
        }
        var points = new ArrayList<>(List.of(new Program.Point(MAIN, entry, load), new Program.Point(MAIN, entry, types)));
        if (report != null) {
            var reporting = new Overlap.Method(report.owner, report.name + report.desc);
            if (overlap.conflict(libraries, reporting).isEmpty() && overlap.conflict(reporting, fixers).isEmpty()) {
                points.add(new Program.Point(MAIN, entry, report));
                symbols.add(new Names.Symbol(report.owner, report.name, report.desc));
            }
        }
        return List.of(new Pass.Site(MAIN, points, symbols));
    }

    private static Names.Symbol initializer(String type) { return new Names.Symbol(type, "<clinit>", "()V"); }
}
