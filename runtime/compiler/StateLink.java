package axial;

import java.io.*;
import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;
import org.objectweb.asm.tree.*;

import static axial.Contracts.*;
import static axial.Families.ref;
import static org.objectweb.asm.Opcodes.*;

/** The constructor owns enumeration, factory calls and the complete neighbour graph. */
final class StateLink {
    private static final String BASE = "net/minecraft/world/level/block/state/";
    private static final String DEFINITION = BASE + "StateDefinition";
    private static final String HOLDER = BASE + "StateHolder", FACTORY = DEFINITION + "$Factory";
    private static final String PROPERTY = BASE + "properties/Property";
    private static final String SORTED = "com/google/common/collect/ImmutableSortedMap";
    private static final String FROZEN = "com/google/common/collect/ImmutableList";
    private static final String IMMUTABLE = "com/google/common/collect/ImmutableMap";
    private static final String IDENTITY = "it/unimi/dsi/fastutil/objects/Reference2ObjectArrayMap";
    private static final String GRID = "com/google/common/collect/ArrayTable";
    private static final String TABLE = "com/google/common/collect/Table";
    private static final String BUILDER = IMMUTABLE + "$Builder";
    private static final String DFU = "com/mojang/serialization/";
    private static final String CODEC = DFU + "MapCodec";
    private static final String OBJECT = "Ljava/lang/Object;", MAP = "Ljava/util/Map;";
    private static final String VALUE = "Ljava/lang/Comparable;";
    private static final String ABSTRACT_STATE = BASE + "AbstractStateHolder";
    private static final String SIMPLE = "(" + OBJECT + ref(FACTORY) + MAP + ")V";
    private static final String CTOR = "(Ljava/util/function/Function;" + OBJECT + ref(FACTORY) + MAP + ")V";
    private static final int FINAL = ACC_PRIVATE | ACC_FINAL, PUBLIC = ACC_PUBLIC, STATIC = ACC_STATIC;

    static String resolve(Contracts c) {
        ClassNode owner = c.owner(DEFINITION);
        c.hierarchy(DEFINITION, "java/lang/Object");
        c.hierarchy(FACTORY, "java/lang/Object");
        c.hierarchy(HOLDER, "java/lang/Object");
        c.hierarchy(PROPERTY, "java/lang/Object");
        if ((c.type(FACTORY).access & ACC_INTERFACE) == 0 || owner.methods.stream().anyMatch(m -> m.name.startsWith("axial$")))
            throw new Refused(Reason.OWNERSHIP_CONFLICT, DEFINITION);
        var ctor = c.method(DEFINITION, "<init>", ACC_PROTECTED, CTOR, SIMPLE);
        c.writes(DEFINITION, ctor, c.field(DEFINITION, "owner", FINAL, OBJECT));
        c.writes(DEFINITION, ctor, c.field(DEFINITION, "propertiesByName", FINAL, ref(SORTED)));
        var states = c.field(DEFINITION, "states", FINAL, ref(FROZEN));
        c.writes(DEFINITION, ctor, states);
        var getter = c.method(DEFINITION, "getPossibleStates", PUBLIC, "()" + ref(FROZEN));
        c.reads(DEFINITION, getter, DEFINITION, states);
        var sort = c.method(SORTED, "copyOf", PUBLIC | STATIC, "(" + MAP + ")" + ref(SORTED));
        c.calls(DEFINITION, ctor, SORTED, sort);
        c.method(FROZEN, "copyOf", PUBLIC | STATIC, "(Ljava/util/Collection;)" + ref(FROZEN));
        if (ctor.descriptor().equals(c.names.descriptor(SIMPLE))) {
            if ((c.type(PROPERTY).access & ACC_INTERFACE) == 0
                    || owner.fields.stream().filter(f -> (f.access & STATIC) == 0).count() != 3)
                throw new Refused(Reason.HIERARCHY, DEFINITION);
            c.hierarchy(ABSTRACT_STATE, "java/lang/Object", HOLDER);
            var create = c.method(FACTORY, "create", PUBLIC | ACC_ABSTRACT,
                "(" + OBJECT + ref(IMMUTABLE) + ")" + ref(ABSTRACT_STATE));
            c.calls(DEFINITION, ctor, FACTORY, create);
            c.method(PROPERTY, "getPossibleValues", PUBLIC | ACC_ABSTRACT, "()Ljava/util/Collection;");
            var populate = neighbours(c, ABSTRACT_STATE, false, ref(TABLE));
            c.calls(DEFINITION, ctor, ABSTRACT_STATE, populate);
            builder(c, false);
            return "plain";
        }
        c.type(CODEC);
        c.method(DEFINITION, "appendPropertyCodec", ACC_PRIVATE | STATIC,
            "(" + ref(CODEC) + "Ljava/util/function/Supplier;Ljava/lang/String;" + ref(PROPERTY) + ")" + ref(CODEC));

        String key = ref(PROPERTY);
        var factory = c.method(FACTORY, "create", PUBLIC | ACC_ABSTRACT,
            "(" + OBJECT + "[" + key + "[" + VALUE + ")" + OBJECT,
            "(" + OBJECT + ref(IDENTITY) + ref(CODEC) + ")" + OBJECT,
            "(" + OBJECT + ref(IMMUTABLE) + ref(CODEC) + ")" + OBJECT);
        boolean indexed = factory.descriptor().contains("[");
        boolean identity = factory.descriptor().contains(ref(IDENTITY));
        if (owner.fields.stream().filter(f -> (f.access & STATIC) == 0).count() != (indexed ? 4 : 3))
            throw new Refused(Reason.OWNERSHIP_CONFLICT, DEFINITION);
        var domain = c.method(PROPERTY, "getPossibleValues", PUBLIC | ACC_ABSTRACT,
            "()Ljava/util/List;", "()Ljava/util/Collection;");
        boolean list = domain.descriptor().equals("()Ljava/util/List;");
        if (indexed && !list || list && !indexed && !identity)
            throw new Refused(Reason.DESCRIPTOR, PROPERTY);
        c.method(HOLDER, "getValue", PUBLIC, "(" + key + ")" + VALUE);
        c.method(HOLDER, "setValue", PUBLIC, "(" + key + VALUE + ")" + OBJECT);
        if (indexed) {
            c.writes(DEFINITION, ctor, c.field(DEFINITION, "propertiesCodec", FINAL, ref(CODEC)));
            c.method(DEFINITION, "createCodec", ACC_PRIVATE | STATIC,
                "(" + OBJECT + "Ljava/util/function/Function;" + MAP + ")" + ref(CODEC));
            c.field(HOLDER, "propertyKeys", FINAL, "[" + key);
            c.field(HOLDER, "propertyValues", FINAL, "[" + VALUE);
            var neighbors = c.field(HOLDER, "neighbors", ACC_PRIVATE, "[[" + OBJECT);
            var initialize = c.method(HOLDER, "initializeNeighbors", 0, "([[" + OBJECT + ")V");
            c.writes(HOLDER, initialize, neighbors);
            c.method(PROPERTY, "getInternalIndex", PUBLIC | ACC_ABSTRACT, "(" + VALUE + ")I");
        } else {
            neighbours(c, HOLDER, identity, list ? MAP : ref(TABLE));
            c.type(DFU + "MapDecoder");
            c.type(DFU + "MapEncoder");
            boolean grid = !list && owner.version >= V9 && (identity || c.type(IMMUTABLE).methods.stream()
                .anyMatch(m -> m.name.equals("builderWithExpectedSize")));
            if (identity) c.method(IDENTITY, "<init>", PUBLIC, "(I)V");
            else builder(c, grid);
            c.method(DFU + "Encoder", "empty", PUBLIC | STATIC, "()" + ref(DFU + "MapEncoder"));
            c.method(DFU + "Decoder", "unit", PUBLIC | STATIC, "(Ljava/util/function/Supplier;)" + ref(DFU + "MapDecoder"));
            c.method(CODEC, "of", PUBLIC | STATIC, "(" + ref(DFU + "MapEncoder") + ref(DFU + "MapDecoder") + ")" + ref(CODEC));
            if (list) return "identity_map";
            if (!grid) {
                if (identity) throw new Refused(Reason.JAVA_TARGET, DEFINITION);
                return "immutable_map";
            }
            c.method(GRID, "create", PUBLIC | STATIC, "(Ljava/lang/Iterable;Ljava/lang/Iterable;)" + ref(GRID));
            c.method(GRID, "create", PUBLIC | STATIC, "(" + ref(TABLE) + ")" + ref(GRID));
            c.method(GRID, "set", PUBLIC, "(II" + OBJECT + ")" + OBJECT);
            c.method(TABLE, "get", PUBLIC | ACC_ABSTRACT, "(" + OBJECT + OBJECT + ")" + OBJECT);
        }
        return indexed ? "indexed" : identity ? "identity_table" : "value_table";
    }

    private static Member neighbours(Contracts c, String owner, boolean identity, String storage) {
        c.field(owner, "values", FINAL, ref(identity ? IDENTITY : IMMUTABLE));
        var field = c.field(owner, "neighbours", ACC_PRIVATE, storage);
        c.method(owner, "getValues", PUBLIC, "()" + (identity ? MAP : ref(IMMUTABLE)));
        var populate = c.method(owner, "populateNeighbours", PUBLIC, "(" + MAP + ")V");
        c.writes(owner, populate, field);
        return populate;
    }

    private static void builder(Contracts c, boolean sized) {
        c.method(IMMUTABLE, sized ? "builderWithExpectedSize" : "builder", PUBLIC | STATIC,
            (sized ? "(I)" : "()") + ref(BUILDER));
        c.method(BUILDER, "put", PUBLIC, "(" + OBJECT + OBJECT + ")" + ref(BUILDER));
        c.method(BUILDER, "build", PUBLIC, "()" + ref(IMMUTABLE));
    }

    static Map<String, byte[]> emit(Inputs inputs, String adapter) throws IOException {
        ClassNode output = inputs.definition(inputs.names.type(DEFINITION)).parse();
        var bindings = new TemplateNames(inputs.names, adapter);
        List<MethodNode> methods = bindings.methods(switch (adapter) {
            case "indexed" -> List.of("Indexed", "StateSpace");
            case "plain" -> List.of("Plain", "StateSpace", "Lookup", "ImmutableValues");
            case "immutable_map" -> List.of("Tables", "StateSpace", "Lookup", "ImmutableValues", "ByMap");
            case "identity_map" -> List.of("Tables", "StateSpace", "Lookup", "ByIdentity");
            default -> List.of("Tables", "GridNeighbours", "StateSpace",
                adapter.equals("identity_table") ? "ByIdentity" : "ByValue");
        });
        String descriptor = inputs.names.descriptor(adapter.equals("plain") ? SIMPLE : CTOR);
        MethodNode ctor = output.methods.stream().filter(m -> m.name.equals("<init>") &&
            m.desc.equals(descriptor)).findFirst().orElseThrow();
        retire(output, ctor, new ArrayList<>(methods));
        for (MethodNode method : methods) {
            if (method.name.equals("<init>")) {
                method.signature = ctor.signature;
                method.access = ctor.access;
            } else method.access = ACC_PRIVATE | ACC_STATIC | ACC_SYNTHETIC;
            output.methods.add(method);
        }
        var writer = new ClassWriter(0);
        output.accept(writer);
        return Map.of(output.name, writer.toByteArray());
    }

    // Only retire private helpers exclusive to the replaced constructor, including lambda bodies.
    private static void retire(ClassNode owner, MethodNode ctor, List<MethodNode> roots) {
        var helpers = new HashMap<String, MethodNode>();
        for (var method : owner.methods)
            if ((method.access & ACC_PRIVATE) != 0) helpers.put(method.name + method.desc, method);
        Set<MethodNode> retired = reachable(owner.name, helpers, List.of(ctor));
        for (var method : owner.methods) if (!retired.contains(method)) roots.add(method);
        retired.removeAll(reachable(owner.name, helpers, roots));
        owner.methods.removeIf(retired::contains);
    }

    private static Set<MethodNode> reachable(String owner, Map<String, MethodNode> helpers, List<MethodNode> roots) {
        var pending = new ArrayDeque<>(roots);
        Set<MethodNode> seen = new HashSet<>();
        while (!pending.isEmpty()) {
            var next = pending.remove();
            if (!seen.add(next)) continue;
            for (var call : calls(next)) {
                MethodNode target = helpers.get(call.key());
                if (target != null && call.owner().equals(owner)) pending.add(target);
            }
        }
        return seen;
    }

    private static final class TemplateNames extends Remapper {
        final Names names;
        final boolean plain;
        final Remapper logical;

        TemplateNames(Names names, String adapter) {
            super(ASM9);
            this.names = names;
            plain = adapter.equals("plain");
            logical = new Remapper(ASM9) {
                @Override public String map(String type) {
                    if (!type.startsWith("schema/")) return type;
                    return switch (type.substring(7)) {
                        case "Plain", "Lookup", "ImmutableValues", "ByMap", "GridNeighbours", "Bindings", "Indexed", "Tables", "ByIdentity", "ByValue", "StateSpace" -> DEFINITION;
                        case "Factory" -> FACTORY;
                        case "Property" -> PROPERTY;
                        case "Values" -> adapter.startsWith("identity_") ? "java/util/Map" : IMMUTABLE;
                        case "Domain" -> adapter.equals("indexed") || adapter.equals("identity_map") ? "java/util/List" : "java/util/Collection";
                        case "State" -> plain ? ABSTRACT_STATE : HOLDER;
                        case "Sorted" -> SORTED;
                        case "Frozen" -> FROZEN;
                        case "Immutable" -> IMMUTABLE;
                        case "Builder" -> BUILDER;
                        case "Grid" -> GRID;
                        case "Table" -> TABLE;
                        case "Identity" -> IDENTITY;
                        case "Codec" -> plain ? "java/lang/Object" : CODEC;
                        case "Encoder", "Decoder", "MapEncoder", "MapDecoder" -> DFU + type.substring(7);
                        default -> throw new IllegalStateException("UNBOUND_TYPE");
                    };
                }
            };
        }

        @Override public Object mapValue(Object value) {
            if ("neighbours".equals(value)) return names.symbol(HOLDER, "neighbours", ref(TABLE)).name();
            if ("populateNeighbours".equals(value)) return names.symbol(HOLDER, "populateNeighbours", "(" + MAP + ")V").name();
            return super.mapValue(value);
        }

        @Override public String map(String type) { return names.type(logical.map(type)); }
        @Override public String mapFieldName(String owner, String name, String desc) {
            return names.symbol(logical.map(owner), name, logical.mapDesc(desc)).name();
        }
        @Override public String mapMethodName(String owner, String name, String desc) {
            if (owner.equals("schema/Tables") && name.startsWith("lambda$new$")) return "axial$default";
            return names.symbol(logical.map(owner), name, logical.mapMethodDesc(desc)).name();
        }

        List<MethodNode> methods(List<String> templates) throws IOException {
            List<MethodNode> methods = new ArrayList<>();
            for (String template : templates) {
                try (var stream = StateLink.class.getResourceAsStream("/templates/schema/" + template + ".class")) {
                    ClassNode target = new ClassNode();
                    new ClassReader(stream).accept(new ClassRemapper(target, this), ClassReader.SKIP_DEBUG);
                    for (var method : target.methods)
                        if ((method.access & ACC_STATIC) != 0 || method.desc.equals(names.descriptor(plain ? SIMPLE : CTOR))) {
                            if (plain) for (var node : method.instructions) {
                                if (node instanceof MethodInsnNode call && call.owner.equals(names.type(PROPERTY))) {
                                    call.setOpcode(INVOKEINTERFACE);
                                    call.itf = true;
                                }
                            }
                            methods.add(method);
                        }
                }
            }
            return methods;
        }
    }
}
