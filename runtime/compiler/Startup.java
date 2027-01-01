package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** Work of the entry point that another thread can do without a visible difference. */
final class Startup {
    static final String MAIN = "net/minecraft/client/main/Main", ENTRY = "main([Ljava/lang/String;)V";
    /** The composed client carries its class order here. A loader defines classes itself and has none. */
    static final String CLASSES = "axial/runtime/startup";
    private static final String UNUSED = "Don't panic!";

    static final Pass DEFINITIONS = new Edges("startup", ONE, p -> entry(p).stream().map(method ->
        new Pass.Site(MAIN, List.of(new Program.Point(MAIN, method, Flow.entry(method))), List.of())).toList(),
        (site, e) -> e.enter(site.points().get(0), Edit.helper("Startup", "begin", "()V")));

    private static final String NATIVE = "com/sun/jna/Native";

    /**
     * The game asks for this library first and gets it from a thread that started with the entry point. The
     * call before the first request waits for it and reports its error. No other library may load meanwhile.
     */
    static final Pass NATIVES = new Edges("native_access", EACH, Startup::natives, (site, e) -> {
        var point = site.points().get(0);
        if (site.owner().equals(MAIN)) {
            e.enter(point, Edit.tell("Startup", "natives", dotted(NATIVE)));
            point = site.points().get(1);
            e.before(point, Edit.helper("Startup", "settle", "()V"));
        } else e.before(point, Edit.helper("Startup", "loaded", "()V"));
        e.movable(List.of(point));
    });

    /** Shape caches only live while the registries start. */
    static final Pass REGISTRIES = Edges.movable("registries", EACH, Startup::registries,
        (site, e) -> site.points().forEach(point -> e.wrap(point, "Geometry", "bootstrap")));

    private static final String BRIDGE_PACKAGE = "ca/weblite/objc/", MESSAGES = BRIDGE_PACKAGE + "Runtime", LOADER = BRIDGE_PACKAGE + "RuntimeUtils";

    /**
     * Native code can't be checked here. This archive was read: loading it sends no message to
     * AppKit.
     */
    static final Pass BRIDGE = bridge("77e34a13bccffc6c8b1a0e3ed46ddb0ea7dd56f2104ecdfacaaec9e4054ac332");

    /** The library that a macOS window needs loads beside the registries. Every message stays where the game sends it. */
    static Pass bridge(String reviewed) {
        return Edges.movable("window_bridge", EACH, p -> bridge(p, reviewed), (site, e) -> site.points().forEach(point -> {
            if (site.owner().equals(MAIN)) e.before(point, Edit.tell("Startup", "bridge", Type.getObjectType(MAIN), dotted(MESSAGES), dotted(LOADER)));
            else e.before(point, Edit.helper("Startup", "bridged", "()V"));
        }));
    }

    /** The game writes an unused crash report to have everything in memory for a real one. It asks the system about all its hardware for that. */
    static final Pass REPORT = Edges.movable("crash_report", ONE, Startup::reports,
        (site, e) -> e.wrap(site.points().get(0), "Startup", "report", site.symbols().stream().map(reserve -> Edit.handle(e.call(reserve))).toArray()));

    private static final String HARDWARE = "oshi/SystemInfo";

    /**
     * The game names the processor on its debug screen and in crash reports. Some systems take long to tell it, so
     * the main thread goes on and the first reader waits. Points: the question, from its first instruction to the
     * one that keeps the answer, then every reader.
     */
    static final Pass PROCESSOR = new Edges("processor_name", ONE, Startup::processors, (site, e) -> {
        var points = site.points();
        e.extract(points.get(0), points.get(1), "axial$processor", "Startup", "processor");
        for (var reader : points.subList(2, points.size())) e.before(reader, Edit.helper("Startup", "processor", "()V"));
    });

    private static List<Pass.Site> processors(Program p) {
        var sites = new ArrayList<Pass.Site>();
        for (var question : p.facts().calls(HARDWARE, "<init>", "()V")) for (var block : question.method().tryCatchBlocks) {
            var first = real(block.start);
            if (!"java/lang/Throwable".equals(block.type) || !(first instanceof TypeInsnNode made) || made.getOpcode() != NEW || !made.desc.equals(HARDWARE)) continue;
            // One straight line that needs nothing from before and leaves nothing but its answer.
            var known = new HashSet<Integer>();
            var last = first;
            boolean closed = true;
            for (; last != null && last.getOpcode() != PUTSTATIC; last = real(last.getNext()))
                if (last instanceof VarInsnNode local) closed &= local.getOpcode() >= ISTORE ? known.add(local.var) || true : known.contains(local.var);
                else closed &= !(last instanceof JumpInsnNode || last instanceof IincInsnNode || last instanceof LookupSwitchInsnNode || last instanceof TableSwitchInsnNode || last.getOpcode() >= IRETURN && last.getOpcode() <= RETURN);
            if (!closed || !(last instanceof FieldInsnNode answer) || !answer.owner.equals(question.owner()) || !answer.desc.equals("Ljava/lang/String;")
                    || !(real(last.getNext()) instanceof JumpInsnNode leave) || leave.getOpcode() != GOTO) continue;
            // An error is dropped.
            var caught = real(block.handler);
            if (caught.getOpcode() != ASTORE || real(caught.getNext()) != real(leave.label)) continue;
            if (p.facts().users(answer.owner + "." + answer.name).stream().anyMatch(user -> !user.equals(answer.owner))) continue;
            var points = new ArrayList<>(List.of(new Program.Point(question.owner(), question.method(), first), new Program.Point(question.owner(), question.method(), last)));
            for (var method : p.code(answer.owner).methods) for (var node : method.instructions)
                if (node instanceof FieldInsnNode read && read != answer && read.owner.equals(answer.owner) && read.name.equals(answer.name)) points.add(new Program.Point(answer.owner, method, read));
            sites.add(new Pass.Site(question.owner(), points, List.of()));
        }
        return sites;
    }

    private static AbstractInsnNode real(AbstractInsnNode node) {
        while (node != null && node.getOpcode() < 0) node = node.getNext();
        return node;
    }

    private static final String AUTHENTICATION = "com/mojang/authlib/yggdrasil/YggdrasilAuthenticationService";

    /** Some releases ask Mojang what the account may do and wait for the answer before they load anything. Its first reader waits instead. */
    static final Pass ACCOUNT = Edges.movable("account", ONE, Startup::accounts,
        (site, e) -> e.wrap(site.points().get(0), "Startup", "account", Type.getReturnType(((MethodInsnNode) site.points().get(0).at()).desc)));

    /** The fixers are built in idle time. A client that loads its resources in place is idle as soon as its start returns. */
    static final Pass IDLE = new Edges("idle", ONE, p -> Fixers.RULES.match(p).isEmpty() || Reload.asynchronous(p) ? List.of() : started(p),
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
        sites.add(new Pass.Site(MAIN, List.of(start.get()), List.of()));
        for (String owner : p.facts().users(BRIDGE_PACKAGE)) {
            // An object of the bridge comes from its constructor or from one of these calls.
            var uses = new ArrayList<Program.Point>();
            for (var method : p.code(owner).methods) for (var node : method.instructions)
                if (node instanceof MethodInsnNode call && call.owner.startsWith(BRIDGE_PACKAGE)
                        && (call.getOpcode() == INVOKESTATIC || call.name.equals("<init>"))) uses.add(new Program.Point(owner, method, call));
            if (uses.isEmpty()) continue;
            sites.add(new Pass.Site(owner, uses, List.of()));
        }
        return sites;
    }

    private static List<Pass.Site> reports(Program p) {
        var sites = new ArrayList<Pass.Site>();
        for (String type : p.facts().literal(UNUSED)) for (var method : p.code(type).methods)
            if (method.desc.equals("()V") && Facts.mentions(method, UNUSED)) for (var call : p.facts().calls(type, method.name, method.desc))
                if (call.owner().equals(MAIN)) sites.add(new Pass.Site(MAIN, List.of(call), reserves(p, method)));
        return sites;
    }

    /** The memory that the game sets aside there, to have some left once it runs out. */
    private static List<Symbol> reserves(Program p, MethodNode method) {
        var found = new ArrayList<Symbol>();
        for (var node : method.instructions) if (node instanceof MethodInsnNode call && call.getOpcode() == INVOKESTATIC && call.desc.equals("()V") && p.game(call.owner)
            && p.code(call.owner).fields.stream().anyMatch(field -> field.desc.equals("[B"))) found.add(Symbol.of(call));
        return found;
    }

    // Later releases ask in the background themselves. Nothing can fail in this method then.
    private static List<Pass.Site> accounts(Program p) {
        var sites = new ArrayList<Pass.Site>();
        for (var method : p.facts().declared("(L" + AUTHENTICATION + ";L")) {
            var api = Type.getReturnType(method.descriptor());
            if (Type.getArgumentTypes(method.descriptor()).length != 2 || api.getSort() != Type.OBJECT || !p.type(api.getInternalName()).isInterface()
                    || p.method(method).tryCatchBlocks.stream().noneMatch(block -> "com/mojang/authlib/exceptions/AuthenticationException".equals(block.type))) continue;
            for (var call : p.facts().calls(method.owner(), method.name(), method.descriptor()))
                if (call.method().name.equals("<init>") && call.at().getOpcode() != INVOKESTATIC) sites.add(new Pass.Site(call.owner(), List.of(call), List.of(method)));
        }
        return sites;
    }

    /** Only a client whose native load certainly starts this library can wait for it there. */
    private static List<Pass.Site> natives(Program p) {
        var entry = entry(p).orElse(null);
        if (entry == null) return List.of();
        var system = p.facts().users("org/lwjgl/system/Library", "initialize");
        for (var node : entry.instructions) {
            // Only later clients load their native libraries here.
            if (!(node instanceof MethodInsnNode load) || load.getOpcode() != INVOKESTATIC || !load.desc.equals("()V") || !system.contains(load.owner)) continue;
            var requests = p.facts().calls(NATIVE, "getLastError", "()I").stream().filter(call -> call.owner().equals(load.owner)).toList();
            var overlap = new Overlap(p);
            if (requests.size() != 1 || overlap.settle(List.of(NATIVE), Overlap.Method.of(load)).isEmpty()) return List.of();
            overlap = new Overlap(p);
            overlap.until(MAIN, entry, load);
            if (!overlap.apart(NATIVE, new Overlap.Method(MAIN, ENTRY))) return List.of();
            return List.of(new Pass.Site(MAIN, List.of(new Program.Point(MAIN, entry, Flow.entry(entry)), new Program.Point(MAIN, entry, load)), List.of()),
                new Pass.Site(load.owner, requests, List.of()));
        }
        return List.of();
    }
}
