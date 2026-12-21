package axial;

import java.util.*;
import java.util.stream.Stream;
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
        static Method of(MethodInsnNode call) { return new Method(call.owner, call.name + call.desc); }
    }

    // A lambda runs where its interface is called. A JDK interface can run it anywhere.
    private record Function(String api, String key, Handle body) {}

    /** A call that the object decides. Every caller shares its targets. */
    private record Dispatch(Method declared) {}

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
    /** Every class that an answer depends on. */
    final Set<String> types = new TreeSet<>();
    private final Set<MethodNode> ran = Collections.newSetFromMap(new IdentityHashMap<>());
    private final Map<String, Map<String, MethodNode>> methods = new HashMap<>();
    private final Map<Method, Body> normal = new HashMap<>(), complete = new HashMap<>();
    private final Map<Object, Body> made = new HashMap<>();
    private final Map<String, Set<String>> supertypes = new HashMap<>();

    Overlap(Program program) { this.program = program; }

    /** Mark every class that this method certainly initializes before it reaches an instruction. */
    void after(String owner, MethodNode method, AbstractInsnNode end) {
        start(owner);
        run(owner, method, end);
    }

    private void start(String type) {
        if (external(type) || !ready.add(type)) return;
        String parent = program.type(type).parent();
        if (!program.type(type).isInterface()) start(parent);
        run(new Method(type, START.key));
    }

    private void run(Method method) {
        var body = method == null ? null : methods(method.owner).get(method.key);
        if (body != null && ran.add(body)) run(method.owner, body, null);
    }

    // What every path passes also ran to its end, unless a handler of this method can continue behind an error.
    private void run(String owner, MethodNode method, AbstractInsnNode end) {
        var code = method.instructions;
        if (code.size() == 0) return;
        var graph = Graph.paths(method, end, true);
        var caught = new BitSet();
        for (var block : method.tryCatchBlocks)
            if (graph.reached(code.indexOf(block.handler)).get(code.size())) caught.set(code.indexOf(block.start), code.indexOf(block.end));
        for (int at : graph.required()) {
            var node = code.get(at);
            if (node == end || caught.get(at)) continue;
            if (node.getOpcode() == NEW) start(((TypeInsnNode) node).desc);
            if (node.getOpcode() == GETSTATIC || node.getOpcode() == PUTSTATIC) start(field((FieldInsnNode) node).owner);
            if (!(node instanceof MethodInsnNode call)) continue;
            if (call.getOpcode() == INVOKESTATIC) start(call.owner);
            if (call.getOpcode() == INVOKESTATIC || call.getOpcode() == INVOKESPECIAL) run(resolve(call.owner, call.name + call.desc));
        }
    }

    /** Only the part of a method before an instruction belongs to a region. */
    void until(String owner, MethodNode method, AbstractInsnNode end) {
        for (boolean errors : new boolean[]{false, true}) {
            var graph = Graph.paths(method, end, errors);
            var part = errors ? graph.reached(0) : graph.passed();
            part.clear(method.instructions.indexOf(end));
            (errors ? complete : normal).put(Method.of(owner, method), body(method.instructions, part, errors));
        }
    }

    /** Initialize one of the candidates now when these roots certainly do so. */
    Optional<String> settle(List<String> candidates, Method... roots) {
        var certain = new Overlap(program);
        certain.ready.addAll(ready);
        for (var root : roots) {
            certain.start(root.owner);
            certain.run(root);
        }
        types.addAll(certain.types);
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
     * Someone has to read what it does with the objects that other classes hand to it.
     */
    boolean isolated(String type) {
        var region = new Region(Failures.ALL, false);
        region.start(null, type);
        region.trace();
        return region.initializers().equals(Set.of(type)) && region.writes.isEmpty()
            && region.owners().noneMatch(program::game) && region.reads.stream().noneMatch(this::changes);
    }

    /**
     * Whether an initializer stays in its own package, which the other region never enters. The native code
     * behind it then has nothing to meet either.
     */
    boolean apart(String type, Method other) {
        String home = type.substring(0, type.lastIndexOf('/') + 1);
        var region = region(Failures.ALL, new Method(type, START.key));
        return region.owners().allMatch(owner -> owner.startsWith(home))
            && Stream.concat(region.writes.stream(), region.reads.stream().filter(this::changes)).allMatch(field -> field.owner.startsWith(home))
            && region(Failures.GAME, other).owners().noneMatch(owner -> owner.startsWith(home));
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
        var region = new Region(failures, true);
        for (var root : roots) {
            region.start(null, root.owner);
            if (!root.key.equals(START.key)) region.call(null, resolve(root.owner, root.key));
        }
        region.trace();
        return region;
    }

    private final class Region {
        private final Failures failures;
        private final boolean handed;
        private final Map<Object, Set<Object>> edges = new LinkedHashMap<>();
        private final Deque<Object> pending = new ArrayDeque<>();
        private final Set<Object> created = new HashSet<>();
        private final Map<String, List<String>> objects = new HashMap<>();
        private final Map<Method, List<Function>> functions = new HashMap<>();
        private final Set<Method> reads = new HashSet<>(), writes = new HashSet<>();

        private Region(Failures failures, boolean handed) {
            this.failures = failures;
            this.handed = handed;
        }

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

        private void create(Object from, String type) {
            if (external(type) || !created.add(type)) return;
            for (String parent : supertypes(type)) {
                objects.computeIfAbsent(parent, p -> new ArrayList<>()).add(type);
                // Libraries outside the program can call every method they declare.
                boolean outside = external(parent);
                for (String key : outside ? declared(parent) : methods(parent).keySet()) {
                    var call = new Dispatch(new Method(parent, key));
                    if (outside || edges.containsKey(call)) call(outside ? from : call, resolve(type, key));
                }
            }
        }

        private void function(Object from, Function function) {
            if (!created.add(function)) return;
            boolean outside = external(function.api);
            for (String parent : supertypes(function.api)) {
                var call = new Dispatch(new Method(parent, function.key));
                functions.computeIfAbsent(call.declared, c -> new ArrayList<>()).add(function);
                if (!outside && edges.containsKey(call)) apply(call, function);
            }
            if (outside) apply(from, function);
        }

        private void dispatch(Dispatch call) {
            var target = call.declared;
            for (String type : objects.getOrDefault(target.owner, List.of())) call(call, resolve(type, target.key));
            for (var function : functions.getOrDefault(target, List.of())) apply(call, function);
        }

        private void apply(Object from, Function function) {
            var body = function.body;
            var target = new Method(body.getOwner(), body.getName() + body.getDesc());
            if (body.getTag() == H_INVOKEVIRTUAL || body.getTag() == H_INVOKEINTERFACE) {
                edge(from, new Dispatch(target));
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
                if (next instanceof Dispatch call) {
                    dispatch(call);
                    continue;
                }
                var method = (Method) next;
                var body = body(method, failures);
                for (String type : body.starts) start(method, type);
                for (String type : body.creates) create(method, type);
                for (var function : body.functions) function(method, function);
                for (var call : body.exact) call(method, resolve(call.owner, call.key));
                for (var call : body.virtual) edge(method, new Dispatch(call));
                for (var field : body.reads) {
                    start(method, field.owner);
                    if (shared(method, field)) reads.add(field);
                    // The value can come from an initializer that already ran.
                    if (ready.contains(field.owner)) contribute(method, field.owner);
                }
                for (var field : body.writes) {
                    start(method, field.owner);
                    if (shared(method, field)) writes.add(field);
                }
            }
        }

        private boolean shared(Method from, Method field) {
            return !from.key.equals(START.key) || !field.owner.equals(from.owner);
        }

        private void contribute(Object from, String type) {
            if (!methods(type).containsKey(START.key)) return;
            var made = handed ? made(type, failures) : body(new Method(type, START.key), failures);
            for (String object : made.creates) create(from, object);
            for (var function : made.functions) function(from, function);
        }

        private Stream<String> owners() {
            return edges.keySet().stream().filter(node -> !(node instanceof Dispatch))
                .map(node -> node instanceof Method method ? method.owner : (String) node);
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
        if (type.startsWith("[") || type.startsWith("org/slf4j/") || type.startsWith("org/apache/logging/")
            || !program.contains(type)) return true;
        types.add(type);
        return false;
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
        if (program.contains(type)) types.add(type);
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
            var node = methods(key.owner).get(key.key);
            return body(node.instructions, failures ? null : Graph.paths(node, null, false).passed(), failures);
        });
    }

    private Body body(InsnList code, BitSet part, boolean failures) {
        var body = new Body();
        for (int i = 0; i < code.size(); i++) if (part == null || part.get(i)) add(body, code.get(i), failures);
        return body;
    }

    // A value of a class that already started comes from its initializer or from what that calls by name.
    private Body made(String type, Failures failing) {
        return made.computeIfAbsent(List.of(type, failing), key -> {
            var all = new Body();
            var seen = new HashSet<Method>();
            var next = new ArrayDeque<>(List.of(new Method(type, START.key)));
            while (!next.isEmpty()) {
                var method = next.remove();
                if (!seen.add(method)) continue;
                var body = body(method, failing);
                all.creates.addAll(body.creates);
                all.functions.addAll(body.functions);
                for (var call : body.exact) {
                    var target = resolve(call.owner, call.key);
                    if (target != null) next.add(target);
                }
            }
            return all;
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
}
