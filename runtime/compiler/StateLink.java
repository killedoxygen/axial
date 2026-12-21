package axial;

import java.util.*;
import java.util.stream.Stream;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Facts.unique;
import static axial.Pass.Cardinality.ONE;
import static org.objectweb.asm.Opcodes.*;

/** The constructor owns enumeration, factory calls and the complete neighbour graph. */
final class StateLink {
    private static final String COLLECT = "com/google/common/collect/", DFU = "com/mojang/serialization/";
    private static final String FROZEN = COLLECT + "ImmutableList", SORTED = COLLECT + "ImmutableSortedMap";
    private static final String IMMUTABLE = COLLECT + "ImmutableMap", CODEC = DFU + "MapCodec";
    private static final String IDENTITY = "it/unimi/dsi/fastutil/objects/Reference2ObjectArrayMap";
    private static final String OBJECT = "Ljava/lang/Object;", MAP = "Ljava/util/Map;", VALUE = "Ljava/lang/Comparable;";
    private static final String NEIGHBOURS = "axial/runtime/Neighbours", ROWS = "axial$neighbours";
    private static final String BUILD = "axial$build";

    /** Points: optionally the write after which the old layout only builds states. Symbols: the fields that remain. */
    static final Pass CONSTRUCTION = new Edges("state_construction", ONE, p -> {
        var sites = new ArrayList<Pass.Site>();
        for (String owner : new TreeSet<>(p.facts().declared(ref(FROZEN)).stream().map(Names.Symbol::owner).toList())) {
            var type = p.code(owner);
            var constructors = type.methods.stream().filter(m -> m.name.equals("<init>")).toList();
            var fields = type.fields.stream().filter(f -> (f.access & ACC_STATIC) == 0).map(f -> f.desc).toList();
            if (constructors.size() != 1 || fields.size() < 3 || !fields.get(2).equals(ref(FROZEN))
                    || !List.of(ref(FROZEN), ref(SORTED)).contains(fields.get(1))
                    || fields.size() > 3 && !fields.subList(3, fields.size()).equals(List.of(ref(CODEC)))) continue;
            var ctor = constructors.get(0);
            var args = Type.getArgumentTypes(ctor.desc);
            if (args.length == 2 && args[1].getDescriptor().startsWith("[L")) sites.add(classic(p, type, ctor));
            else if (ctor.desc.matches("\\((Ljava/util/function/Function;)?" + OBJECT + "L[^;]+;" + MAP + "\\)V")) sites.add(modern(p, type, ctor));
        }
        return sites;
    }, (site, e) -> {
        e.link(site.template());
        if (site.points().isEmpty()) return;
        var owner = site.symbols().get(0);
        var properties = site.symbols().get(1);
        var tail = new ArrayList<AbstractInsnNode>(List.of(new VarInsnNode(ALOAD, 0), new VarInsnNode(ALOAD, 0), e.get(owner),
            new InsnNode(ACONST_NULL), new VarInsnNode(ALOAD, 0), e.get(properties)));
        if (properties.descriptor().equals(ref(SORTED)))
            tail.add(new MethodInsnNode(INVOKEINTERFACE, "java/util/Map", "values", "()Ljava/util/Collection;", true));
        tail.addAll(List.of(new InsnNode(ACONST_NULL), new MethodInsnNode(INVOKESTATIC, site.owner(), BUILD,
            "(" + OBJECT.repeat(2) + "Ljava/util/Collection;" + OBJECT + ")" + ref(FROZEN), false),
            e.put(site.symbols().get(2)), new InsnNode(RETURN)));
        e.finish(site.points().get(0), tail.toArray(AbstractInsnNode[]::new));
    });

    /**
     * Points: where a state of the old layout reads its table and looks a neighbour up. Symbols: the table and the method
     * that filled it. This class and the constructor above change together. A loader decides for each class alone, but none
     * supports these clients.
     */
    static final Pass TRANSITIONS = new Edges("state_transitions", ONE, p -> CONSTRUCTION.match(p).stream()
        .filter(site -> !site.points().isEmpty()).map(site -> transitions(p, site.points().get(0))).toList(), (site, e) -> {
            site.symbols().forEach(e::remove);
            e.replace(site.points().get(0), e.get(e.shared(ROWS, ref(NEIGHBOURS))));
            e.replace(site.points().get(1), new VarInsnNode(ALOAD, 0),
                Edit.helper("Neighbours", "get", "(" + ref(NEIGHBOURS) + OBJECT.repeat(3) + ")" + OBJECT));
        });

    private static String ref(String name) { return "L" + name + ";"; }

    // The old layout constructs its own states. Its property validation and order stay in place.
    private static Pass.Site classic(Program p, ClassNode type, MethodNode ctor) {
        var flow = p.flow(type.name, ctor);
        var writes = Stream.of(ctor.instructions.toArray()).filter(n -> n instanceof FieldInsnNode f
            && f.getOpcode() == PUTFIELD && f.owner.equals(type.name)).map(FieldInsnNode.class::cast).toList();
        var args = Type.getArgumentTypes(ctor.desc);
        var state = (MethodInsnNode) unique(ctor.instructions, n -> n instanceof MethodInsnNode call && call.name.equals("<init>")
            && call.desc.startsWith("(" + args[0] + ref(IMMUTABLE) + "L"), "state");
        if (writes.size() != 3 || !writes.get(0).desc.equals(args[0].getDescriptor()) || flow.definition(state, 3).getOpcode() != ACONST_NULL
                || !Facts.is(flow.definition(writes.get(2), 1), FROZEN, "copyOf", "(Ljava/util/Collection;)" + ref(FROZEN))
                || !flow.owns(writes.get(1))) throw new Contracts.Refused(Contracts.Reason.BEHAVIOR, type.name);
        var template = states(p, type, "Classic", "StateSpace", "Rows", "ImmutableValues")
            .type("Block", args[0].getInternalName()).type("Direct", state.owner)
            .type("Hidden", Type.getArgumentTypes(state.desc)[2].getInternalName()).type("Factory", "java/lang/Object")
            .member("Direct.<init>", new Names.Symbol(state.owner, state.name, state.desc));
        return new Pass.Site(type.name, List.of(new Program.Point(type.name, ctor, writes.get(1))),
            writes.stream().map(f -> new Names.Symbol(f.owner, f.name, f.desc)).toList(), template);
    }

    // Nothing but the retired end of the constructor fills the table, and one lookup reads it.
    private static Pass.Site transitions(Program p, Program.Point retired) {
        var table = neighbours(p, p.code(retired.owner()));
        var populate = called(p, p.code(retired.owner()), "(" + MAP + ")V");
        var type = p.code(table.owner());
        var fill = p.method(populate);
        var reads = new ArrayList<Program.Point>();
        for (var method : type.methods) for (var node : method.instructions)
            if (method != fill && node instanceof FieldInsnNode field && field.name.equals(table.name()) && field.desc.equals(table.descriptor()))
                reads.add(new Program.Point(type.name, method, field));
        var read = unique(reads, point -> true, "reads");
        var flow = p.flow(read);
        var get = flow.use(read.at());
        var code = retired.method().instructions;
        if (!table.descriptor().equals(ref(COLLECT + "ImmutableTable")) || !populate.owner().equals(type.name)
                || !Facts.is(get, COLLECT + "ImmutableTable", "get", "(" + OBJECT.repeat(2) + ")" + OBJECT) || flow.definition(get, 0) != read.at()
                || !(read.at().getPrevious() instanceof VarInsnNode self) || self.var != 0
                || Stream.of(read.method().instructions.toArray()).anyMatch(n -> n.getOpcode() == ASTORE && ((VarInsnNode) n).var == 0)
                || !p.facts().subclasses(type.name).isEmpty() || inherited(p, type.name, populate)
                || !p.facts().calls(populate.owner(), populate.name(), populate.descriptor()).stream().allMatch(call -> call.method() == retired.method()
                    && code.indexOf(call.at()) > code.indexOf(retired.at()))) throw new Contracts.Refused(Contracts.Reason.BEHAVIOR, type.name);
        return new Pass.Site(type.name, List.of(read, new Program.Point(type.name, read.method(), get)), List.of(table, populate));
    }

    private static boolean inherited(Program p, String type, Names.Symbol method) {
        var parents = p.type(type);
        return Stream.concat(Stream.ofNullable(parents.parent()), parents.interfaces().stream()).anyMatch(parent -> p.members(parent).stream()
            .anyMatch(m -> m.name.equals(method.name()) && m.desc.equals(method.descriptor())) || inherited(p, parent, method));
    }

    // A factory creates each state. Its parameters fix how a state holds its values.
    private static Pass.Site modern(Program p, ClassNode type, MethodNode ctor) {
        var args = Type.getArgumentTypes(ctor.desc);
        String factory = args[args.length - 2].getInternalName();
        var create = unique(p.code(factory).methods, m -> (m.access & ACC_ABSTRACT) != 0, "factory");
        boolean codec = args.length == 4, indexed = create.desc.contains("[" + VALUE), identity = create.desc.contains(ref(IDENTITY));
        var sources = new ArrayList<>(List.of(!codec ? "Plain" : indexed ? "Indexed" : "Tables", "StateSpace"));
        if (!indexed) {
            boolean sized = p.members(IMMUTABLE).stream().anyMatch(m -> m.name.equals("builderWithExpectedSize"));
            // A state that keeps its transitions in a table accepts a finished one through a variable handle.
            boolean grid = codec && type.version >= V9 && (identity || sized) && neighbours(p, type).descriptor().equals(ref(COLLECT + "Table"));
            sources.add(grid ? "GridNeighbours" : "Lookup");
            if (identity) sources.add("ByIdentity");
            else sources.addAll(grid ? List.of("ByValue") : codec ? List.of("ImmutableValues", "ByMap") : List.of("ImmutableValues"));
        }
        var template = states(p, type, sources.toArray(String[]::new)).type("Factory", factory)
            .member("Factory.create", new Names.Symbol(factory, create.name, create.desc))
            .member("<init>", new Names.Symbol(type.name, ctor.name, ctor.desc))
            .member("owner", p.only(type.name, OBJECT)).member("propertiesByName", p.only(type.name, ref(SORTED)))
            .member("states", p.only(type.name, ref(FROZEN)));
        if (indexed) template.member("propertiesCodec", p.only(type.name, ref(CODEC)))
            .member("createCodec", p.only(type.name, "(" + OBJECT + "Ljava/util/function/Function;" + MAP + ")" + ref(CODEC)));
        else if (codec) template.member("appendPropertyCodec", p.only(type.name, "(" + ref(CODEC) + "Ljava/util/function/Supplier;Ljava/lang/String;"
            + ref(property(p, type).owner()) + ")" + ref(CODEC)));
        return new Pass.Site(type.name, List.of(), List.of(), template);
    }

    /** Placeholders that every layout shares. */
    private static Template states(Program p, ClassNode type, String... sources) {
        var domain = property(p, type);
        var connect = called(p, type, "(" + MAP + ")V", "([[" + OBJECT + ")V");
        var template = new Template(p, type.name, sources).type("Bindings", type.name).type("State", connect.owner())
            .type("Property", domain.owner()).type("Domain", Type.getReturnType(domain.descriptor()).getInternalName())
            .type("Codec", p.contains(CODEC) ? CODEC : "java/lang/Object").type("Identity", IDENTITY)
            .type("Sorted", SORTED).type("Frozen", FROZEN).type("Immutable", IMMUTABLE).type("Builder", IMMUTABLE + "$Builder")
            .type("Grid", COLLECT + "ArrayTable").type("Table", COLLECT + "Table")
            .member("Property.getPossibleValues", domain);
        for (String name : List.of("Encoder", "Decoder", "MapEncoder", "MapDecoder")) template.type(name, DFU + name);
        if (connect.descriptor().startsWith("([")) {
            // The transition row of a property follows the order of its values.
            called(p, p.code(connect.owner()), "(" + VALUE + ")I");
            return template.member("State.initializeNeighbors", connect);
        }
        var values = unique(p.code(connect.owner()).methods, m -> (m.access & ACC_PUBLIC) != 0
            && List.of("()" + ref(IMMUTABLE), "()" + MAP).contains(m.desc), "values");
        return template.type("Values", Type.getReturnType(values.desc).getInternalName())
            .member("State.getValues", new Names.Symbol(connect.owner(), values.name, values.desc))
            .member("State.populateNeighbours", connect).member("State.neighbours", neighbours(p, type));
    }

    private static Names.Symbol property(Program p, ClassNode type) {
        return called(p, type, "()Ljava/util/Collection;", "()Ljava/util/List;");
    }

    /** The field that a state fills when it learns about all other states. */
    private static Names.Symbol neighbours(Program p, ClassNode type) {
        var populate = called(p, type, "(" + MAP + ")V");
        var write = (FieldInsnNode) unique(p.method(populate).instructions, n -> n.getOpcode() == PUTFIELD, "neighbours");
        return new Names.Symbol(write.owner, write.name, write.desc);
    }

    /** The one method of another game class that this class calls with such a descriptor. */
    private static Names.Symbol called(Program p, ClassNode type, String... descriptors) {
        var found = new LinkedHashSet<Names.Symbol>();
        for (var method : type.methods) for (var node : method.instructions)
            if (node instanceof MethodInsnNode call && !call.owner.equals(type.name) && !call.name.equals("<init>")
                    && List.of(descriptors).contains(call.desc) && p.game(call.owner)) found.add(new Names.Symbol(call.owner, call.name, call.desc));
        return unique(found, s -> true, type.name);
    }
}
