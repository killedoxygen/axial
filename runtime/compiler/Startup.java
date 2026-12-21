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
    private static final String UNUSED = "Don't panic!";

    static final Pass DEFINITIONS = new Edges("startup", ONE, p -> entry(p).stream().map(method ->
        new Pass.Site(MAIN, List.of(new Program.Point(MAIN, method, Flow.entry(method))), List.of())).toList(),
        (site, e) -> e.enter(site.points().get(0), Edit.helper("Startup", "begin", "()V")));

    private static final String NATIVE = "com/sun/jna/Native";

    /**
     * The game asks for this library first and gets it from a thread that started with the entry point. The
     * call before the first request waits for it and reports its error.
     */
    static final Pass NATIVES = new Edges("native_access", EACH, Startup::natives, (site, e) -> {
        var point = site.points().get(0);
        if (site.owner().equals(MAIN)) e.enter(point, Edit.tell("Startup", "natives", dotted(NATIVE)));
        else {
            e.before(point, Edit.helper("Startup", "loaded", "()V"));
            e.movable(site.points());
        }
    });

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

    /** The original order returns wherever a loader cannot show that it runs the classes of the proof. */
    static final Pass LIBRARIES = Edges.movable("libraries", ONE, p -> p.role(Libraries.class, Startup::libraries).sites(), (site, e) -> {
        var points = site.points();
        if (points.size() == 3) {
            e.wrap(points.get(0), "Startup", "load", arguments(site, points.get(2)));
            e.wrap(points.get(2), "Startup", "report");
        } else e.wrap(points.get(0), "Startup", "load", arguments(site));
        e.before(points.get(1), Edit.helper("Startup", "check", "()V"));
    });

    /** Older clients load no library here. Only the report can run beside the fixers. */
    static final Pass REPORT = Edges.movable("crash_report", ONE, Startup::reports, (site, e) -> {
        e.before(site.points().get(0), Edit.tell("Startup", "fixers", arguments(site, site.points().get(1))));
        e.wrap(site.points().get(1), "Startup", "report");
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

    /** The class whose loader finds the game, the proof, the types that both sides need, the types of the fixers and what runs beside them. */
    private static Object[] arguments(Pass.Site site, Program.Point... beside) {
        var types = site.symbols().stream().map(type -> dotted(type.owner())).toList();
        var all = new ArrayList<Object>(List.of(Type.getObjectType(MAIN), site.proof().id(),
            String.join(",", types.subList(2, types.size())), String.join(",", types.subList(0, 2))));
        for (var point : beside) all.add(Edit.handle((MethodInsnNode) point.at()));
        return all.toArray();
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

    /** What the entry method starts before it touches the registries. Only later clients load their native libraries here. */
    private record Launch(MethodNode entry, MethodInsnNode load, FieldInsnNode types, MethodInsnNode optimize, MethodInsnNode report) {
        Overlap.Method loading() { return Overlap.Method.of(load); }
        Overlap.Method reporting() { return Overlap.Method.of(report); }
        Overlap.Method[] fixers() { return new Overlap.Method[]{new Overlap.Method(types.owner, "<clinit>()V"), new Overlap.Method(optimize.owner, "<clinit>()V")}; }
        Program.Point point(AbstractInsnNode at) { return new Program.Point(MAIN, entry, at); }
    }

    private static Launch launch(Program p) {
        var entry = entry(p).orElse(null);
        if (entry == null) return null;
        var system = p.facts().users("org/lwjgl/system/Library", "initialize");
        var reports = p.facts().literal(UNUSED);
        var builders = p.facts().users("com/mojang/datafixers/DataFixerBuilder", "<init>");
        var flow = p.flow(MAIN, entry);
        MethodInsnNode load = null, optimize = null, report = null;
        FieldInsnNode types = null;
        for (var node : entry.instructions) {
            if (!(node instanceof MethodInsnNode call) || call.getOpcode() != INVOKESTATIC) continue;
            if (load == null && call.desc.equals("()V") && system.contains(call.owner)) load = call;
            if (builders.contains(call.owner) && call.desc.startsWith("(Ljava/util/Set;)")
                    && flow.definition(call, 0) instanceof FieldInsnNode field && field.getOpcode() == GETSTATIC) {
                optimize = call;
                types = field;
            }
            if (report == null && call.desc.equals("()V") && reports.contains(call.owner)
                    && p.code(call.owner).methods.stream().anyMatch(m -> m.name.equals(call.name) && m.desc.equals(call.desc)
                        && (m.access & ACC_PUBLIC) != 0 && Facts.mentions(m, UNUSED))) report = call;
        }
        if (types == null || load != null && !flow.dominates(load, types)) return null;
        return new Launch(entry, load, types, optimize, report != null && flow.dominates(load == null ? types : load, report) ? report : null);
    }

    /** The types that both sides need start first when the fixers certainly begin with them. Null when the two can still meet. */
    private static List<Names.Symbol> apart(Overlap overlap, Overlap.Method other, Overlap.Method... fixers) {
        var symbols = new ArrayList<Names.Symbol>();
        for (var fixer : fixers) symbols.add(new Names.Symbol(fixer.owner(), "<clinit>", "()V"));
        for (int left = SETTLED;; left--) {
            var conflict = overlap.conflict(other, fixers);
            if (conflict.isEmpty()) return symbols;
            var shared = overlap.settle(conflict.get(), fixers);
            if (left == 0 || shared.isEmpty()) return null;
            symbols.add(new Names.Symbol(shared.get(), "<clinit>", "()V"));
        }
    }

    private record Libraries(List<Pass.Site> sites) {}

    /**
     * The client loads its native libraries before it first touches the data fixers. Their initializers
     * move to another thread only when the two regions can neither block nor observe each other. The
     * unused crash report that loads the reporting classes gets a third thread when it shares nothing with either.
     */
    private static Libraries libraries(Program p) {
        var launch = p.role(Launch.class, Startup::launch);
        if (launch == null || launch.load == null) return new Libraries(List.of());
        var overlap = new Overlap(p);
        overlap.after(MAIN, launch.entry, launch.load);
        var symbols = apart(overlap, launch.loading(), launch.fixers());
        if (symbols == null) return new Libraries(List.of());
        var points = new ArrayList<>(List.of(launch.point(launch.load), launch.point(launch.types)));
        if (launch.report != null && overlap.conflict(launch.loading(), launch.reporting()).isEmpty()
                && overlap.conflict(launch.reporting(), launch.fixers()).isEmpty()) points.add(launch.point(launch.report));
        return new Libraries(List.of(new Pass.Site(MAIN, points, symbols, null, new Pass.Proof("libraries", overlap.types))));
    }

    private static List<Pass.Site> reports(Program p) {
        var launch = p.role(Launch.class, Startup::launch);
        if (launch == null || launch.load != null || launch.report == null) return List.of();
        var overlap = new Overlap(p);
        overlap.after(MAIN, launch.entry, launch.types);
        var symbols = apart(overlap, launch.reporting(), launch.fixers());
        return symbols == null ? List.of() : List.of(new Pass.Site(MAIN, List.of(launch.point(launch.types), launch.point(launch.report)),
            symbols, null, new Pass.Proof("crash_report", overlap.types)));
    }

    /**
     * Only a client whose native load certainly starts this library can wait for it there. The other libraries
     * must not load meanwhile, so the wrapped call has to end this work first.
     */
    private static List<Pass.Site> natives(Program p) {
        var launch = p.role(Launch.class, Startup::launch);
        if (launch == null || launch.load == null) return List.of();
        var requests = p.facts().calls(NATIVE, "getLastError", "()I").stream().filter(call -> call.owner().equals(launch.load.owner)).toList();
        if (requests.size() != 1 || p.role(Libraries.class, Startup::libraries).sites().isEmpty()
                || new Overlap(p).settle(List.of(NATIVE), launch.loading()).isEmpty()) return List.of();
        var overlap = new Overlap(p);
        overlap.until(MAIN, launch.entry, launch.load);
        if (!overlap.apart(NATIVE, new Overlap.Method(MAIN, ENTRY))) return List.of();
        return List.of(new Pass.Site(MAIN, List.of(launch.point(Flow.entry(launch.entry))), List.of()),
            new Pass.Site(launch.load.owner, requests, List.of()));
    }
}
