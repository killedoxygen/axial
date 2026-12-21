package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/**
 * Whether two startup regions can run at once. Two threads deadlock only when each can start an
 * initializer that leads to one the other already runs. Reflection and native code are outside this model.
 */
final class Overlap {
    record Method(String owner, String key) {
        static Method of(String owner, MethodNode method) { return new Method(owner, method.name + method.desc); }
    }

    // A lambda runs where its interface is called. A JDK interface can run it anywhere.
    private record Function(String api, String key, Handle body) {}

    private static final class Body {
        final Set<String> starts = new LinkedHashSet<>(), creates = new LinkedHashSet<>();
        final Set<Method> exact = new LinkedHashSet<>(), virtual = new LinkedHashSet<>();
        final Set<Function> functions = new LinkedHashSet<>();
        final Set<Method> reads = new LinkedHashSet<>(), writes = new LinkedHashSet<>();
    }

    /** Whose code takes part when it only runs on the way to an exception. */
    private enum Failures { NONE, GAME, ALL }

    private static final Method START = new Method(null, "<clinit>()V");
    private final Program program;
    private final Set<String> ready = new HashSet<>();
    private final Map<String, Map<String, MethodNode>> methods = new HashMap<>();
    private final Map<Method, Body> normal = new HashMap<>(), complete = new HashMap<>();
    private final Map<String, Set<String>> supertypes = new HashMap<>();

    Overlap(Program program) { this.program = program; }

    /** Mark every class that this method certainly initializes before it reaches an instruction. */
    void after(String owner, MethodNode method, AbstractInsnNode end) {
        start(owner);
        run(owner, method, end, new HashSet<>());
    }

    private void start(String type) {
        if (external(type) || !ready.add(type)) return;
        String parent = program.type(type).parent();
        if (!program.type(type).isInterface()) start(parent);
        var initializer = methods(type).get(START.key);
        if (initializer != null) run(type, initializer, null, new HashSet<>());
    }

    private void run(String owner, MethodNode method, AbstractInsnNode end, Set<MethodNode> active) {
        if (!active.add(method)) return;
        for (var node : method.instructions) {
            // Code after a branch can be conditional.
            if (node == end || node instanceof JumpInsnNode || node instanceof TableSwitchInsnNode
                    || node instanceof LookupSwitchInsnNode || node.getOpcode() == ATHROW) return;
            if (node.getOpcode() == NEW) start(((TypeInsnNode) node).desc);
            if (node.getOpcode() == GETSTATIC || node.getOpcode() == PUTSTATIC) start(field((FieldInsnNode) node).owner);
            if (!(node instanceof MethodInsnNode call)) continue;
            if (call.getOpcode() == INVOKESTATIC) start(call.owner);
            if (call.getOpcode() != INVOKESTATIC && call.getOpcode() != INVOKESPECIAL) continue;
            var target = resolve(call.owner, call.name + call.desc);
            if (target != null) run(target.owner, methods(target.owner).get(target.key), null, active);
        }
        active.remove(method);
    }

    /** Initialize one of the candidates now when these roots certainly do so. */
    Optional<String> settle(List<String> candidates, Method... roots) {
        var certain = new Overlap(program);
        certain.ready.addAll(ready);
        for (var root : roots) {
            certain.start(root.owner);
            certain.run(root.owner, methods(root.owner).get(root.key), null, new HashSet<>());
        }
        var found = candidates.stream().filter(type -> certain.ready.contains(type)).findFirst();
        found.ifPresent(this::start);
        return found;
    }

    /**
     * What the two regions can meet in: the initializers of one cycle, or a field. Each side also has
     * to stay clear of the other when it fails.
     */
    Optional<List<String>> conflict(Method first, Method... second) {
        var found = region(Failures.GAME, first).conflict(region(Failures.NONE, second));
        return found.isPresent() ? found : region(Failures.GAME, second).conflict(region(Failures.NONE, first));
    }

    /**
     * Whether an initializer can run beside anything. It then waits for no other initializer, reads no
     * field that can change and leaves its results in its own class, whatever every other thread does.
     */
    boolean isolated(String type) {
        var region = region(Failures.ALL, new Method(type, START.key));
        return region.initializers().equals(Set.of(type)) && region.writes.isEmpty()
            && region.edges.keySet().stream().noneMatch(node -> program.game(node instanceof Method method ? method.owner : (String) node))
            && region.reads.stream().noneMatch(this::changes);
    }

    // The platform declares constants, apart from the standard streams.
    private boolean changes(Method field) {
        if (!program.contains(field.owner)) return field.owner.equals("java/lang/System");
        return program.code(field.owner).fields.stream().anyMatch(f -> field.key.equals(f.name + f.desc) && (f.access & ACC_FINAL) == 0);
    }

    /**
     * Everything one region can start. Code that only runs on the way to an exception takes part on request.
     * Libraries fail through their own checks, so a pair of regions only needs the game's failure paths.
     */
    private Region region(Failures failures, Method... roots) {
        var region = new Region(failures);
        for (var root : roots) {
            region.start(null, root.owner);
            if (!root.key.equals(START.key)) region.call(null, resolve(root.owner, root.key));
        }
        region.trace();
        return region;
    }

    private final class Region {
        private final Failures failures;
        private final Map<Object, Set<Object>> edges = new LinkedHashMap<>();
        private final Deque<Object> pending = new ArrayDeque<>();
        private final Set<String> created = new LinkedHashSet<>();
        private final Set<Function> functions = new LinkedHashSet<>();
        private final Map<String, Map<String, Set<Object>>> dispatched = new HashMap<>();
        private final Set<Method> reads = new HashSet<>(), writes = new HashSet<>();

        private Region(Failures failures) { this.failures = failures; }

        private void edge(Object from, Object to) {
            if (from != null) edges.get(from).add(to);
            if (edges.putIfAbsent(to, new LinkedHashSet<>()) == null) pending.add(to);
        }

        private void start(Object from, String type) {
            if (!external(type) && !ready.contains(type)) edge(from, type);
        }

        private void call(Object from, Method target) {
            if (target != null) edge(from, target);
        }

        private void virtual(Object from, Method target) {
            if (!dispatched.computeIfAbsent(target.key, k -> new HashMap<>())
                    .computeIfAbsent(target.owner, k -> new LinkedHashSet<>()).add(from)) return;
            for (var type : List.copyOf(created))
                if (supertypes(type).contains(target.owner)) call(from, resolve(type, target.key));
            for (var function : List.copyOf(functions))
                if (function.key.equals(target.key) && supertypes(function.api).contains(target.owner)) apply(from, function);
        }

        private void create(Object from, String type) {
            if (external(type) || !created.add(type)) return;
            for (String parent : supertypes(type)) {
                if (external(parent)) {
                    // Libraries outside the program can call every method they declare.
                    for (String key : declared(parent)) call(from, resolve(type, key));
                } else for (String key : methods(parent).keySet())
                    for (var caller : callers(key, parent)) call(caller, resolve(type, key));
            }
        }

        private void function(Object from, Function function) {
            if (!functions.add(function)) return;
            if (external(function.api)) apply(from, function);
            else for (String parent : supertypes(function.api))
                for (var caller : callers(function.key, parent)) apply(caller, function);
        }

        private List<Object> callers(String key, String owner) {
            return List.copyOf(dispatched.getOrDefault(key, Map.of()).getOrDefault(owner, Set.of()));
        }

        private void apply(Object from, Function function) {
            var body = function.body;
            var target = new Method(body.getOwner(), body.getName() + body.getDesc());
            if (body.getTag() == H_INVOKEVIRTUAL || body.getTag() == H_INVOKEINTERFACE) {
                virtual(from, target);
                return;
            }
            if (body.getTag() == H_NEWINVOKESPECIAL) create(from, body.getOwner());
            if (body.getTag() != H_INVOKESPECIAL) start(from, body.getOwner());
            call(from, resolve(target.owner, target.key));
        }

        private void trace() {
            for (Object next; (next = pending.poll()) != null;) {
                if (next instanceof String type) {
                    var declaration = program.type(type);
                    if (!declaration.isInterface()) {
                        start(type, declaration.parent());
                        // Only an interface with a default method starts together with its class.
                        for (String api : supertypes(type))
                            if (!external(api) && program.type(api).isInterface() && methods(api).values().stream()
                                    .anyMatch(m -> (m.access & (ACC_ABSTRACT | ACC_STATIC)) == 0)) start(type, api);
                    }
                    if (methods(type).containsKey(START.key)) call(type, new Method(type, START.key));
                    continue;
                }
                var method = (Method) next;
                var body = body(method, failures);
                boolean initializer = method.key.equals(START.key);
                for (String type : body.starts) start(method, type);
                for (String type : body.creates) create(method, type);
                for (var function : body.functions) function(method, function);
                for (var call : body.exact) call(method, resolve(call.owner, call.key));
                for (var call : body.virtual) virtual(method, call);
                for (var field : body.reads) {
                    start(method, field.owner);
                    if (!initializer || !field.owner.equals(method.owner)) reads.add(field);
                    // The value can come from an initializer that already ran.
                    if (ready.contains(field.owner)) contribute(method, field.owner);
                }
                for (var field : body.writes) {
                    start(method, field.owner);
                    if (!initializer || !field.owner.equals(method.owner)) writes.add(field);
                }
            }
        }

        private void contribute(Object from, String type) {
            var initializer = methods(type).get(START.key);
            if (initializer == null) return;
            var body = body(new Method(type, START.key), failures);
            for (String made : body.creates) create(from, made);
            for (var function : body.functions) function(from, function);
        }

        private Set<String> initializers() {
            var found = new LinkedHashSet<String>();
            for (var node : edges.keySet())
                if (node instanceof String type && methods(type).containsKey(START.key)) found.add(type);
            return found;
        }

        private Set<Object> from(Object node) {
            var found = new HashSet<Object>();
            var next = new ArrayDeque<Object>(List.of(node));
            while (!next.isEmpty()) for (var target : edges.get(next.remove())) if (found.add(target)) next.add(target);
            return found;
        }

        Optional<List<String>> conflict(Region other) {
            for (var field : writes)
                if (other.reads.contains(field) || other.writes.contains(field)) return Optional.of(List.of(field.toString()));
            for (var field : other.writes) if (reads.contains(field)) return Optional.of(List.of(field.toString()));
            var shared = initializers();
            shared.retainAll(other.initializers());
            var later = new HashMap<String, Set<Object>>();
            for (String type : shared) {
                later.put(type, other.from(type));
                later.get(type).retainAll(shared);
            }
            for (String type : shared) for (var next : from(type))
                if (!next.equals(type) && later.containsKey(next) && later.get(next).contains(type))
                    return Optional.of(List.of(type, (String) next));
            return Optional.empty();
        }
    }

    // Logging starts through reflection and serves every thread from the first message on.
    private boolean external(String type) {
        return type.startsWith("[") || type.startsWith("org/slf4j/") || type.startsWith("org/apache/logging/")
            || !program.contains(type);
    }

    private Map<String, MethodNode> methods(String type) {
        return methods.computeIfAbsent(type, name -> {
            var found = new LinkedHashMap<String, MethodNode>();
            for (var method : program.code(name).methods) found.put(method.name + method.desc, method);
            return found;
        });
    }

    private Set<String> supertypes(String type) {
        var known = supertypes.get(type);
        if (known != null) return known;
        var found = new LinkedHashSet<>(Set.of(type));
        if (program.known(type)) {
            var declaration = program.type(type);
            if (declaration.parent() != null) found.addAll(supertypes(declaration.parent()));
            for (String api : declaration.interfaces()) found.addAll(supertypes(api));
        }
        supertypes.put(type, found);
        return found;
    }

    private final Map<String, Set<String>> declared = new HashMap<>();

    private Set<String> declared(String type) {
        return declared.computeIfAbsent(type, name -> {
            var found = new HashSet<String>();
            if (program.known(name)) for (var method : program.members(name))
                if (!method.name.startsWith("<") && (method.access & (ACC_STATIC | ACC_PRIVATE)) == 0) found.add(method.name + method.desc);
            return found;
        });
    }

    private Method resolve(String owner, String key) {
        for (String type = owner; type != null && !external(type); type = program.type(type).parent()) {
            var method = methods(type).get(key);
            if (method != null && (method.access & ACC_ABSTRACT) == 0) return new Method(type, key);
        }
        for (String type : supertypes(owner)) {
            if (external(type) || !program.type(type).isInterface()) continue;
            var method = methods(type).get(key);
            if (method != null && (method.access & ACC_ABSTRACT) == 0) return new Method(type, key);
        }
        return null;
    }

    private Method field(FieldInsnNode use) {
        for (String type : supertypes(use.owner))
            if (!external(type) && program.code(type).fields.stream().anyMatch(f -> f.name.equals(use.name) && f.desc.equals(use.desc)))
                return new Method(type, use.name + use.desc);
        return new Method(use.owner, use.name + use.desc);
    }

    private Body body(Method method, Failures failing) {
        boolean failures = failing == Failures.ALL || failing == Failures.GAME && program.game(method.owner);
        return (failures ? complete : normal).computeIfAbsent(method, key -> {
            var code = methods(key.owner).get(key.key).instructions;
            var body = new Body();
            var reached = failures ? null : normal(code);
            for (int i = 0; i < code.size(); i++) if (reached == null || reached.get(i)) add(body, code.get(i), failures);
            return body;
        });
    }

    private void add(Body body, AbstractInsnNode node, boolean failures) {
        switch (node.getOpcode()) {
            case NEW -> {
                body.starts.add(((TypeInsnNode) node).desc);
                body.creates.add(((TypeInsnNode) node).desc);
            }
            case GETSTATIC -> body.reads.add(field((FieldInsnNode) node));
            case PUTSTATIC -> {
                // Old compilers cache class literals. Every thread stores the same value.
                if (!((FieldInsnNode) node).name.startsWith("class$")) body.writes.add(field((FieldInsnNode) node));
            }
            case INVOKESTATIC, INVOKESPECIAL, INVOKEVIRTUAL, INVOKEINTERFACE -> {
                var call = (MethodInsnNode) node;
                var target = new Method(call.owner, call.name + call.desc);
                if (node.getOpcode() == INVOKESTATIC) body.starts.add(call.owner);
                (node.getOpcode() == INVOKESTATIC || node.getOpcode() == INVOKESPECIAL ? body.exact : body.virtual).add(target);
                // The standard streams belong to the process.
                if (call.owner.equals("java/lang/System") && call.name.matches("set(Out|Err)"))
                    body.writes.add(new Method(call.owner, call.name.substring(3).toLowerCase(Locale.ROOT) + "Ljava/io/PrintStream;"));
            }
            case INVOKEDYNAMIC -> {
                var link = (InvokeDynamicInsnNode) node;
                String api = Type.getReturnType(link.desc).getInternalName();
                if (!failures && api.equals("java/lang/Thread$UncaughtExceptionHandler")) return;
                boolean lambda = link.bsm.getOwner().equals("java/lang/invoke/LambdaMetafactory");
                for (Object argument : link.bsmArgs)
                    if (argument instanceof Handle handle && handle.getDesc().startsWith("("))
                        body.functions.add(new Function(lambda ? api : "java/lang/Object",
                            lambda ? link.name + link.bsmArgs[0] : link.name, handle));
            }
            default -> {}
        }
    }

    // Instructions on some path from the entry to a return. A loop that never returns keeps its whole body.
    private static BitSet normal(InsnList code) {
        int size = code.size();
        var next = new ArrayList<BitSet>();
        var previous = new ArrayList<BitSet>();
        for (int i = 0; i < size; i++) {
            next.add(new BitSet());
            previous.add(new BitSet());
        }
        var ends = new BitSet();
        for (int i = 0; i < size; i++) {
            var node = code.get(i);
            int op = node.getOpcode();
            var targets = new ArrayList<LabelNode>();
            if (node instanceof JumpInsnNode jump) targets.add(jump.label);
            if (node instanceof TableSwitchInsnNode table) { targets.addAll(table.labels); targets.add(table.dflt); }
            if (node instanceof LookupSwitchInsnNode table) { targets.addAll(table.labels); targets.add(table.dflt); }
            for (var label : targets) next.get(i).set(code.indexOf(label));
            if (op >= IRETURN && op <= RETURN) ends.set(i);
            else if (op != ATHROW && op != GOTO && op != TABLESWITCH && op != LOOKUPSWITCH && i + 1 < size) next.get(i).set(i + 1);
        }
        for (int i = 0; i < size; i++) {
            int from = i;
            next.get(i).stream().forEach(to -> previous.get(to).set(from));
        }
        var start = new BitSet();
        if (size > 0) start.set(0);
        var forward = reach(start, next);
        ends.and(forward);
        if (ends.isEmpty()) return forward;
        forward.and(reach(ends, previous));
        return forward;
    }

    private static BitSet reach(BitSet from, List<BitSet> edges) {
        var found = (BitSet) from.clone();
        var pending = new ArrayDeque<Integer>();
        from.stream().forEach(pending::add);
        while (!pending.isEmpty())
            edges.get(pending.remove()).stream().filter(i -> !found.get(i)).forEach(i -> { found.set(i); pending.add(i); });
        return found;
    }
}
