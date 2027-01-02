package axial;

import java.util.*;
import java.util.function.Consumer;
import java.util.regex.Pattern;
import java.util.stream.Collectors;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import org.objectweb.asm.tree.analysis.*;

import static org.objectweb.asm.Opcodes.*;

/**
 * Code of mods that a loader runs with each class: the hooks of Mixin's plugins, and transformers. A linked class never
 * meets it again, so it may do nothing but change that class. Whatever this cannot judge counts as more.
 */
final class Hooks {
    private static final Set<String> NAMES = Set.of("preApply", "postApply", "transform", "castVote", "handlesClass", "processClass", "processClassWithFlags", "afterProcessing");
    private static final List<String> TRANSFORMERS = List.of("cpw/mods/modlauncher/api/ITransformer", "cpw/mods/modlauncher/serviceapi/ILaunchPluginService",
        "net/neoforged/neoforgespi/transformation/ClassProcessor");
    /** Loaders, Mixin and libraries. They keep nothing for a mod but what it hands them. */
    private static final Pattern LIBRARY = Pattern.compile("(javax?|jdk|sun|com/sun|org/(objectweb/asm|spongepowered|slf4j|apache/(logging|commons)|jetbrains|quiltmc/loader)|com/google/(common|gson)"
        + "|com/llamalad7/mixinextras|it/unimi/dsi/fastutil|gnu/trove|kotlin|net/fabricmc/(loader|api)|net/(minecraftforge|neoforged)"
        + "|cpw/mods|net/minecraft/launchwrapper)/.*");
    /** Values that nobody can change, and logs. */
    private static final Pattern FIXED = Pattern.compile("[A-Z]|Ljava/lang/(String|Class|CharSequence|Number|Integer|Long|Short|Byte|Character|Boolean|Float|Double);|Ljava/util/(regex/Pattern|Locale);"
        + "|Ljava/nio/(file/Path|charset/Charset);|Ljava/io/(File|PrintStream);|Lorg/objectweb/asm/(Type|Handle);"
        + "|L(java/util/logging|org/(slf4j|apache/logging/log4j|spongepowered/asm/logging))/(I?Logger|Marker);");
    private static final Pattern READS = Pattern.compile("((get(?!And)|is|has|contains|find|values|entry|key|value|name|map|flatMap|filter|any|all|none|first|last|optional|orElse|to|compareTo|equals)([A-Z0-9].*)?"
        + "|size|length|iterator|listIterator|next|(parallelS|s)tream|hashCode|forEach|ordinal|clone|collect|count|matche[sr]|peek|sub(List|Map|Set|string|Sequence)|(starts|ends)With|charAt|indexOf|lastIndexOf)");
    /** Code that this cannot follow, and what leaves the game. */
    private static final Pattern UNKNOWN = Pattern.compile("java/lang/(reflect/.*\\.(invoke|newInstance|set).*|invoke/.*|Class\\.newInstance|Thread(?!\\.(currentThread|getContextClassLoader)).*|Runtime\\..*|ProcessBuilder.*|System\\.(set|clear|load|exit).*)"
        + "|(sun/misc|jdk/internal/misc)/Unsafe\\..*|java/util/ServiceLoader.*|java/util/concurrent/(Executor|CompletableFuture|ForkJoin).*|java/net/.*"
        + "|java/nio/file/Files\\.(write|create|delete|move|copy|new.*(Writer|Out).*|set).*|java/io/(File(OutputStream|Writer)|RandomAccessFile|PrintWriter)\\.<init>.*|java/io/File\\.(create|delete|mk|rename|set).*");
    private static final Pattern CHANGES = Pattern.compile("java/util/(Collections|Arrays)\\.(addAll|sort|fill|reverse|shuffle|swap|setAll|rotate|copy).*|java/lang/System\\.arraycopy.*");
    /** Static calls that make something new, or only look. */
    private static final Pattern FRESH = Pattern.compile("(new|of|empty|create|builder|check|require|assert).*");
    /** What can call an object of a mod that it gets. */
    private static final Pattern CALLERS = Pattern.compile("(org/(objectweb|spongepowered)|net|cpw)/.*");
    private static final int LIMIT = 2000;
    /** What a class file calls the place that makes a lambda. */
    private static final int DYNAMIC = 18;
    /** Whatever is there before the hooks run. */
    private static final Set<String> LASTING = Set.of("?");

    /** Which lasting objects a value belongs to. Nothing for new ones and for what the loader passes in. */
    private record Value(int getSize, Set<String> from) implements org.objectweb.asm.tree.analysis.Value {}

    private record Body(String owner, MethodNode method) {}

    private final Map<String, byte[]> classes;
    private final Map<String, Set<String>> children;
    /** Every property that is set, or null where that is unknown. */
    private final Set<String> properties;
    private final Map<String, ClassNode> nodes = new HashMap<>();
    private final Map<String, Set<String>> switches = new HashMap<>();
    /** Every class with those inside it. Only they can use what is private there. */
    private final Map<String, List<String>> nests;
    /** Every type that a lambda of the game has. */
    private Set<String> lambdas;

    /** The classes of a game with the direct subtypes of each. */
    Hooks(Map<String, byte[]> classes, Map<String, Set<String>> children, Set<String> properties) {
        this.classes = classes;
        this.children = children;
        this.properties = properties;
        nests = classes.keySet().stream().collect(Collectors.groupingBy(Hooks::outermost));
    }

    private static String outermost(String type) {
        int end = type.indexOf('$', type.lastIndexOf('/') + 2);
        return end < 0 ? type : type.substring(0, end);
    }

    /** The transformers of mods: those that the loader named, and on Forge and NeoForge all that their services can bring. */
    Set<String> transformers(Collection<String> named, boolean services) {
        var found = new TreeSet<>(named);
        if (services) for (String api : TRANSFORMERS) found.addAll(below(api));
        found.removeIf(LIBRARY.asMatchPredicate());
        return found;
    }

    /** What the hooks of a class change or ask beside the class that they get. Empty for one that may be left out. */
    Set<String> beyond(String type) {
        if (!classes.containsKey(type)) return Set.of(type);
        var run = new Run(type, NAMES);
        run.kept.removeIf(field -> resets(run, type, field));
        // Mixin calls both around each mixin, so one can leave something for the other.
        var after = NAMES.stream().filter(name -> !name.equals("preApply")).collect(Collectors.toSet());
        if (!run.kept.isEmpty() && (!new Run(type, after).kept.isEmpty() || !run.kept.stream().allMatch(field -> run.alone(GETFIELD, field)))) run.beyond.addAll(run.kept);
        return run.beyond;
    }

    /** Whether every hook of a class sets a field of its own object before anything else, and only what the hooks run reads it there. */
    private boolean resets(Run run, String type, String field) {
        String name = field.substring(field.indexOf('.') + 1);
        var above = new ArrayList<String>();
        for (String at = type; at != null && own(at); at = node(at).superName) above.add(at);
        var homes = above.stream().filter(at -> node(at).fields.stream().anyMatch(own -> own.name.equals(name))).toList();
        if (homes.size() != 1) return false;
        String home = homes.get(0);
        if (node(home).fields.stream().anyMatch(own -> own.name.equals(name) && (own.access & (ACC_PUBLIC | ACC_STATIC)) != 0)) return false;
        var hooks = new HashMap<String, MethodNode>();
        for (String at : above) for (var method : node(at).methods)
            if (NAMES.contains(method.name) && (method.access & (ACC_ABSTRACT | ACC_STATIC | ACC_PRIVATE)) == 0) hooks.putIfAbsent(method.name + method.desc, method);
        var heirs = below(home);
        String place = home.substring(0, home.lastIndexOf('/') + 1);
        // Another class below the same one has objects of its own, as long as it reads nothing but itself.
        return hooks.values().stream().allMatch(method -> starts(method, name)) && classes.keySet().stream().filter(user -> heirs.contains(user) || user.startsWith(place)).allMatch(user ->
            node(user).methods.stream().allMatch(method -> Arrays.stream(method.instructions.toArray()).noneMatch(code ->
                code.getOpcode() == GETFIELD && ((FieldInsnNode) code).name.equals(name) && heirs.contains(((FieldInsnNode) code).owner)
                    && (!itself(method, code.getPrevious()) || above.contains(user) && !run.entered.containsKey(new Body(user, method))))));
    }

    private static boolean itself(MethodNode method, AbstractInsnNode code) { return (method.access & ACC_STATIC) == 0 && code instanceof VarInsnNode load && load.getOpcode() == ALOAD && load.var == 0; }

    /** Whether a method begins by setting a field of its object to a constant or to what it got. */
    private static boolean starts(MethodNode method, String field) {
        var code = Arrays.stream(method.instructions.toArray()).filter(node -> node.getOpcode() >= 0).toList();
        for (int i = 0; i + 2 < code.size() && itself(method, code.get(i)) && code.get(i + 1).getOpcode() <= ALOAD && code.get(i + 2) instanceof FieldInsnNode set && set.getOpcode() == PUTFIELD; i += 3)
            if (set.name.equals(field)) return true;
        return false;
    }

    private ClassNode node(String name) {
        return nodes.computeIfAbsent(name, key -> {
            var node = new ClassNode();
            new ClassReader(classes.get(key)).accept(node, ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
            for (var method : node.methods) for (var code : method.instructions.toArray())
                if (code instanceof FieldInsnNode field && field.getNext() instanceof JumpInsnNode jump && switches(field.owner).contains(field.name)) skip(method.instructions, field, jump);
            return node;
        });
    }

    /** Leaves out the code behind a switch that is off. */
    private static void skip(InsnList code, FieldInsnNode field, JumpInsnNode jump) {
        boolean instance = field.getOpcode() == GETFIELD;
        if (!instance && field.getOpcode() != GETSTATIC || instance && !(field.getPrevious() instanceof VarInsnNode) || jump.getOpcode() != IFEQ && jump.getOpcode() != IFNE) return;
        if (instance) code.remove(field.getPrevious());
        code.remove(field);
        if (jump.getOpcode() == IFEQ) code.set(jump, new JumpInsnNode(GOTO, jump.label));
        else code.remove(jump);
    }

    /** The fields of a class that only a property turns on, as long as nobody sets that one. */
    private Set<String> switches(String type) {
        return switches.computeIfAbsent(type, key -> {
            if (properties == null || !own(type)) return Set.of();
            var node = new ClassNode();
            new ClassReader(classes.get(type)).accept(node, ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
            var writes = node.methods.stream().flatMap(method -> Arrays.stream(method.instructions.toArray())).filter(code -> code.getOpcode() == PUTSTATIC || code.getOpcode() == PUTFIELD)
                .map(FieldInsnNode.class::cast).filter(write -> write.owner.equals(type)).collect(Collectors.groupingBy(write -> write.name));
            return node.fields.stream().filter(field -> (field.access & ACC_FINAL) != 0 && field.desc.equals("Z") && writes.getOrDefault(field.name, List.of()).size() == 1
                && off(writes.get(field.name).get(0))).map(field -> field.name).collect(Collectors.toSet());
        });
    }

    /** Whether this stores what {@code Boolean.getBoolean} or a comparison with null says about a property that is not set. */
    private boolean off(FieldInsnNode write) {
        var value = write.getPrevious();
        String asks = "java/lang/Boolean.getBoolean";
        if (value instanceof LabelNode end && end.getPrevious().getOpcode() == ICONST_0 && end.getPrevious().getPrevious() instanceof LabelNode none
            && none.getPrevious() instanceof JumpInsnNode over && over.getOpcode() == GOTO && over.label == end
            && over.getPrevious() != null && over.getPrevious().getOpcode() == ICONST_1 && over.getPrevious().getPrevious() instanceof JumpInsnNode test && test.getOpcode() == IFNULL && test.label == none) {
            value = test.getPrevious();
            asks = "java/lang/System.getProperty";
        }
        return value instanceof MethodInsnNode call && asks.equals(call.owner + "." + call.name) && call.desc.startsWith("(Ljava/lang/String;)")
            && call.getPrevious() instanceof LdcInsnNode property && !properties.contains(property.cst);
    }

    /** Every method that creates an object of a type. None where others can, too. */
    private List<Body> makers(String type) {
        if ((node(type).access & ACC_PUBLIC) != 0) return List.of();
        String home = type.substring(0, type.lastIndexOf('/') + 1);
        return classes.keySet().stream().filter(name -> name.startsWith(home) && name.indexOf('/', home.length()) < 0).flatMap(name -> node(name).methods.stream().filter(method ->
            Arrays.stream(method.instructions.toArray()).anyMatch(code -> code.getOpcode() == NEW && ((TypeInsnNode) code).desc.equals(type))).map(method -> new Body(name, method))).toList();
    }

    private boolean own(String name) { return classes.containsKey(name) && !LIBRARY.matcher(name).matches(); }

    /** Whether a lambda can stand behind a type, where no class shows what it does. */
    private boolean open(String type) {
        if (!own(type) || (node(type).access & ACC_INTERFACE) == 0) return false;
        if (lambdas == null) {
            lambdas = new HashSet<>();
            for (byte[] bytes : classes.values()) {
                var reader = new ClassReader(bytes);
                char[] text = new char[reader.getMaxStringLength()];
                for (int i = 1; i < reader.getItemCount(); i++) if (reader.getItem(i) > 0 && reader.readByte(reader.getItem(i) - 1) == DYNAMIC)
                    lambdas.add(Type.getReturnType(reader.readUTF8(reader.getItem(reader.readUnsignedShort(reader.getItem(i) + 2)) + 2, text)).getInternalName());
            }
        }
        return lambdas.contains(type);
    }

    private Set<String> below(String type) {
        var all = new LinkedHashSet<>(Set.of(type));
        for (var pending = new ArrayDeque<>(all); !pending.isEmpty();) for (String child : children.getOrDefault(pending.poll(), Set.of())) if (all.add(child)) pending.add(child);
        return all;
    }

    /** Every code of a mod that a call can reach. */
    private Set<Body> bodies(String owner, String name, String desc, boolean virtual) {
        var found = new LinkedHashSet<Body>();
        for (String type : virtual ? below(owner) : Set.of(owner)) {
            var pending = new ArrayDeque<>(List.of(type));
            search:
            for (String at; (at = pending.poll()) != null;) if (own(at)) {
                var node = node(at);
                for (var method : node.methods) if (method.name.equals(name) && method.desc.equals(desc) && (method.access & ACC_ABSTRACT) == 0) {
                    found.add(new Body(at, method));
                    break search;
                }
                if (node.superName != null) pending.add(node.superName);
                pending.addAll(node.interfaces);
            }
        }
        return found;
    }

    /** Follows the hooks of one class until nothing new comes up. */
    private final class Run extends Interpreter<Value> {
        private final Set<String> beyond = new TreeSet<>(), kept = new TreeSet<>();
        /** What went into objects of libraries, and what their fields can have of that. */
        private final Set<String> inside = new HashSet<>(), held = new HashSet<>();
        private final Map<Body, List<Set<String>>> entered = new LinkedHashMap<>();
        private final Map<Body, Set<String>> returned = new HashMap<>();
        private final Map<String, Set<String>> fields = new HashMap<>();
        /** What a library enters once it has an object that these hooks made, under a mark that values carry like a lasting object. */
        private final Map<String, Consumer<Value>> callbacks = new HashMap<>();
        private final Set<Body> called = new HashSet<>();
        /** What runs before the hooks do. It may change anything, and only shows what their object has in its fields. */
        private final Set<Body> early = new HashSet<>();
        private final Set<String> entering = new HashSet<>();
        private boolean more = true;
        private Body at;

        Run(String type, Set<String> names) {
            super(ASM9);
            for (var maker : makers(type)) {
                enter(maker, arguments(maker, new Value(1, LASTING)));
                early.add(maker);
            }
            settle();
            for (String at = type; at != null && own(at); at = node(at).superName) for (var method : node(at).methods)
                if (names.contains(method.name) && (method.access & (ACC_ABSTRACT | ACC_STATIC)) == 0) enter(new Body(at, method), new Value(1, Set.of(type)));
            settle();
        }

        private void settle() {
            while (more && beyond.isEmpty()) {
                more = false;
                for (var body : List.copyOf(entered.keySet())) try {
                    at = body;
                    new Analyzer<>(this).analyze(body.owner, body.method);
                } catch (AnalyzerException | RuntimeException malformed) {
                    note(body.owner + "." + body.method.name);
                }
                at = null;
                if (entered.size() > LIMIT) beyond.add("LIMIT");
            }
        }

        private boolean early() { return at != null && early.contains(at); }

        private void note(String what) { if (!early()) beyond.add(what); }

        /** Whether this met every code that reads or sets a field. */
        private boolean alone(int opcode, String field) {
            String owner = field.substring(0, field.indexOf('.')), name = field.substring(owner.length() + 1);
            if (node(owner).fields.stream().noneMatch(own -> own.name.equals(name) && (own.access & ACC_PRIVATE) != 0)) return false;
            return nests.get(outermost(owner)).stream().allMatch(type -> node(type).methods.stream().allMatch(method ->
                entered.containsKey(new Body(type, method)) || Arrays.stream(method.instructions.toArray()).noneMatch(code ->
                    code.getOpcode() == opcode && code instanceof FieldInsnNode use && use.owner.equals(owner) && use.name.equals(name))));
        }

        private void grow(Set<String> known, Collection<String> with) { more |= known.addAll(with); }

        private void change(Set<String> lasting) { for (String name : lasting) if (!callbacks.containsKey(name)) note(name); }

        private void put(Set<String> into, Collection<String> what) { if (!early()) grow(into, what); }

        /** The locals that a body starts with, as far as they are known. */
        private void enter(Body body, Value... values) {
            var locals = entered.get(body);
            if (early() ? locals == null && early.add(body) : early.remove(body)) more = true;
            if (locals == null) {
                more = true;
                entered.put(body, locals = new ArrayList<>());
            }
            int local = 0;
            for (var value : values) {
                while (locals.size() <= local) locals.add(new HashSet<>());
                grow(locals.get(local), value.from);
                local += value.getSize;
            }
        }

        private Value value(Type type, Collection<String> from) {
            if (type == Type.VOID_TYPE) return null;
            return new Value(type.getSize(), FIXED.matcher(type.getDescriptor()).matches() ? Set.of() : Set.copyOf(from));
        }

        @Override public Value newValue(Type type) { return type == null ? new Value(1, Set.of()) : value(type, Set.of()); }

        @Override public Value newParameterValue(boolean instance, int local, Type type) {
            var locals = entered.get(at);
            return value(type, local < locals.size() ? locals.get(local) : Set.of());
        }

        @Override public Value copyOperation(AbstractInsnNode node, Value value) { return value; }

        @Override public Value newOperation(AbstractInsnNode node) {
            if (node instanceof FieldInsnNode field) return value(Type.getType(field.desc), choice(field.owner) ? Set.of() : Set.of(field.owner + "." + field.name));
            if (node.getOpcode() == NEW) return new Value(1, early() ? LASTING : make(((TypeInsnNode) node).desc));
            return new Value(node.getOpcode() == LCONST_0 || node.getOpcode() == LCONST_1 || node.getOpcode() == DCONST_0 || node.getOpcode() == DCONST_1
                || node instanceof LdcInsnNode constant && (constant.cst instanceof Long || constant.cst instanceof Double) ? 2 : 1, Set.of());
        }

        private boolean choice(String type) { return LIBRARY.matcher(type).matches() && classes.containsKey(type) && (node(type).access & ACC_ENUM) != 0; }

        /** A library can call every method of an object that it gets. */
        private Set<String> make(String type) {
            if (!own(type)) return Set.of();
            String mark = "new " + type;
            callbacks.putIfAbsent(mark, any -> {
                for (String owner = type; owner != null && own(owner); owner = node(owner).superName) for (var method : node(owner).methods)
                    if ((method.access & (ACC_STATIC | ACC_ABSTRACT | ACC_PRIVATE)) == 0 && !method.name.equals("<init>")) call(new Body(owner, method), any, new Value(1, Set.of(mark)));
            });
            return Set.of(mark);
        }

        /** Lets a library enter a body, with the values that are known and with anything for the rest. */
        private void call(Body body, Value any, Value... known) {
            if (!early() && called.add(body)) grow(inside, returned.getOrDefault(body, Set.of()));
            enter(body, arguments(body, any, known));
        }

        private Value[] arguments(Body body, Value any, Value... known) {
            var values = new ArrayList<>(List.of(known));
            var types = new ArrayList<>(List.of(Type.getArgumentTypes(body.method.desc)));
            if ((body.method.access & ACC_STATIC) == 0) types.add(0, Type.getObjectType(body.owner));
            for (int i = values.size(); i < types.size(); i++) values.add(value(types.get(i), any.from));
            return values.toArray(new Value[0]);
        }

        @Override public Value unaryOperation(AbstractInsnNode node, Value value) {
            switch (node.getOpcode()) {
                case PUTSTATIC:
                    note(((FieldInsnNode) node).owner + "." + ((FieldInsnNode) node).name);
                    return null;
                case GETFIELD:
                    var field = (FieldInsnNode) node;
                    String name = field.owner + "." + field.name;
                    if (!own(field.owner)) return value(Type.getType(field.desc), with(value.from, held));
                    var known = fields.getOrDefault(name, Set.of());
                    return value(Type.getType(field.desc), known.isEmpty() || !alone(PUTFIELD, name) ? with(value.from, known) : known);
                case CHECKCAST: return value(Type.getObjectType(((TypeInsnNode) node).desc), value.from);
                case LNEG, DNEG, I2L, I2D, L2D, F2L, F2D, D2L: return new Value(2, Set.of());
                case NEWARRAY, ANEWARRAY: return new Value(1, early() ? LASTING : Set.of());
                default: return new Value(1, Set.of());
            }
        }

        @Override public Value binaryOperation(AbstractInsnNode node, Value a, Value b) {
            switch (node.getOpcode()) {
                case PUTFIELD:
                    var field = (FieldInsnNode) node;
                    if (!own(field.owner)) change(a.from);
                    else if (!early() && !callbacks.keySet().containsAll(a.from)) kept.add(field.owner + "." + field.name);
                    if (own(field.owner)) grow(fields.computeIfAbsent(field.owner + "." + field.name, name -> new HashSet<>()), b.from);
                    else put(held, b.from);
                    return null;
                case AALOAD:
                    return new Value(1, with(a.from, inside));
                case LALOAD, DALOAD, LADD, LSUB, LMUL, LDIV, LREM, LSHL, LSHR, LUSHR, LAND, LOR, LXOR, DADD, DSUB, DMUL, DDIV, DREM: return new Value(2, Set.of());
                default: return new Value(1, Set.of());
            }
        }

        @Override public Value ternaryOperation(AbstractInsnNode node, Value array, Value index, Value value) {
            change(array.from);
            put(inside, value.from);
            return null;
        }

        @Override public Value naryOperation(AbstractInsnNode node, List<? extends Value> values) {
            if (node instanceof MethodInsnNode call) {
                if (restores(call)) return null;
                boolean instance = call.getOpcode() != INVOKESTATIC;
                return invoke(call.owner, call.name, call.desc, instance, instance && call.getOpcode() != INVOKESPECIAL, List.copyOf(values));
            }
            if (!(node instanceof InvokeDynamicInsnNode site)) return new Value(1, early() ? LASTING : Set.of());
            if (!site.bsm.getOwner().startsWith("java/")) note(site.bsm.getOwner());
            if (!site.bsm.getOwner().equals("java/lang/invoke/LambdaMetafactory")) return value(Type.getReturnType(site.desc), Set.of());
            var target = (Handle) site.bsmArgs[1];
            String mark = "lambda " + System.identityHashCode(node);
            callbacks.put(mark, any -> lambda(target, List.copyOf(values), any));
            return new Value(1, Set.of(mark));
        }

        /** Whether this gives the thread another class loader, and each way on from here gives it the old one back. */
        private boolean restores(MethodInsnNode call) {
            if (!call.owner.equals("java/lang/Thread") || !call.name.equals("setContextClassLoader")) return false;
            var code = at.method.instructions;
            var flow = new Flow(at.owner, at.method);
            var ways = Graph.paths(at.method, null, true);
            var seen = new BitSet();
            for (var pending = new ArrayDeque<>(List.of(code.indexOf(call))); !pending.isEmpty();) {
                var node = code.get(pending.poll());
                int op = node.getOpcode();
                if (op == ATHROW || op >= IRETURN && op <= RETURN) return false;
                if (node instanceof MethodInsnNode set && set.owner.equals(call.owner) && set.name.equals(call.name)) {
                    if (!(flow.definition(set, 0) instanceof MethodInsnNode thread) || !thread.name.equals("currentThread")) return false;
                    if (flow.definition(set, 1) instanceof MethodInsnNode old && old.owner.equals(call.owner) && old.name.equals("getContextClassLoader") && flow.dominates(old, call)) continue;
                }
                ways.successors.get(code.indexOf(node)).stream().filter(next -> !seen.get(next)).forEach(next -> {
                    seen.set(next);
                    pending.add(next);
                });
            }
            return true;
        }

        private static Set<String> from(Collection<? extends Value> values) {
            var from = new HashSet<String>();
            for (var value : values) from.addAll(value.from);
            return from;
        }

        private static Set<String> with(Set<String> one, Set<String> other) {
            var all = new HashSet<>(one);
            all.addAll(other);
            return all;
        }

        private void lambda(Handle target, List<Value> captured, Value any) {
            boolean create = target.getTag() == H_NEWINVOKESPECIAL, instance = !create && target.getTag() != H_INVOKESTATIC;
            var values = new ArrayList<>(captured);
            if (create) values.add(0, new Value(1, make(target.getOwner())));
            var bodies = own(target.getOwner()) ? bodies(target.getOwner(), target.getName(), target.getDesc(), instance && target.getTag() != H_INVOKESPECIAL) : Set.<Body>of();
            for (var body : bodies) call(body, any, values.toArray(new Value[0]));
            if (!bodies.isEmpty()) return;
            var types = Type.getArgumentTypes(target.getDesc());
            for (int i = values.size() - (instance || create ? 1 : 0); i < types.length; i++) values.add(i < 0 ? any : value(types[i], any.from));
            var result = invoke(target.getOwner(), target.getName(), target.getDesc(), instance || create, instance, values);
            if (result != null) put(inside, result.from);
        }

        private Value invoke(String owner, String name, String desc, boolean instance, boolean virtual, List<Value> values) {
            var result = Type.getReturnType(desc);
            if (owner.startsWith("[")) return value(result, from(values));
            var from = new HashSet<String>();
            var bodies = own(owner) ? bodies(owner, name, desc, virtual) : Set.<Body>of();
            for (var body : bodies) {
                enter(body, values.toArray(new Value[0]));
                from.addAll(returned.getOrDefault(body, Set.of()));
            }
            // A mod can extend a transformer of the loader, or stand before another one, which has its own verdict.
            if (instance && NAMES.contains(name) && (virtual ? TRANSFORMERS.contains(owner) : LIBRARY.matcher(owner).matches())) return value(result, Set.of());
            boolean open = virtual && (open(owner) || owner.startsWith("java/util/function/"));
            if (!bodies.isEmpty() && !open) return value(result, from);
            String member = owner + "." + name;
            boolean reads = !open && READS.matcher(name).matches(), fresh = FRESH.matcher(name).matches();
            var given = from(values.subList(instance ? 1 : 0, values.size()));
            // An object of a mod can have its method from a library.
            if (own(owner) ? !reads && !open && !inherits(owner) : !LIBRARY.matcher(owner).matches()) note(member);
            if (UNKNOWN.matcher(member).matches()) note(member);
            if (CALLERS.matcher(owner).matches()) change(given);
            boolean changes = instance ? !reads : CHANGES.matcher(member).matches();
            if (changes) {
                change(values.get(0).from);
                put(inside, given);
                if (!owner.startsWith("java/")) put(held, given);
            }
            // Nothing tells what such a call is for.
            if (!instance && !reads && !fresh && result == Type.VOID_TYPE && Arrays.stream(Type.getArgumentTypes(desc)).allMatch(type -> FIXED.matcher(type.getDescriptor()).matches())) note(member);
            from.addAll(from(values));
            if (early()) from.addAll(LASTING);
            if (instance) from.addAll(inside);
            var any = new HashSet<>(from);
            any.removeAll(callbacks.keySet());
            for (String mark : from) if (callbacks.containsKey(mark) && entering.add(mark)) try {
                callbacks.get(mark).accept(new Value(1, any));
            } finally {
                entering.remove(mark);
            }
            if (!instance && !fresh && !owner.startsWith("java/util/") && Type.getArgumentCount(desc) == 0) from.add(member);
            return value(result, from);
        }

        /** Whether a library stands above a class. */
        private boolean inherits(String type) {
            for (String at = type; at != null; at = node(at).superName) {
                if (!own(at)) return !at.equals("java/lang/Object");
                for (String api : node(at).interfaces) if (!own(api) || inherits(api)) return true;
            }
            return false;
        }

        @Override public void returnOperation(AbstractInsnNode node, Value value, Value expected) {
            grow(returned.computeIfAbsent(at, body -> new HashSet<>()), value.from);
            if (called.contains(at)) grow(inside, value.from);
        }

        @Override public Value merge(Value a, Value b) {
            if (a.getSize != b.getSize) return new Value(1, Set.of());
            if (a.from.containsAll(b.from)) return a;
            return new Value(a.getSize, with(a.from, b.from));
        }
    }
}
