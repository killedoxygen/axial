package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;
import static org.objectweb.asm.Opcodes.*;

/** Logical declarations resolve into exact physical contracts once per compilation. */
final class Contracts {
    enum Reason { MISSING, AMBIGUOUS, UNVERIFIED, MISSING_CLASS, AMBIGUOUS_CLASS, MISSING_MEMBER, DESCRIPTOR, ACCESS, AMBIGUOUS_MEMBER,
                  HIERARCHY, BEHAVIOR, JAVA_TARGET, OWNERSHIP_CONFLICT, HELPER_CONFLICT,
                  MISSING_PREREQUISITE, OUTPUT_CONFLICT }
    record Refusal(Reason code, String symbol) {}
    static final class Refused extends RuntimeException {
        final Refusal reason;
        Refused(Reason code, String symbol) {
            super(code + ": " + symbol);
            reason = new Refusal(code, symbol);
        }
    }

    record Member(String name, String descriptor, int access) {}
    record Boundary(String archive, String sha256, int version, int access,
                    String parent, List<String> interfaces, Map<String, Member> members) {}
    record Edge(String from, String to, int opcode) {}
    record Capability(String id, List<String> requires, String adapterFamily, Set<String> ownedClasses,
                      Set<String> dependencyClasses, Map<String, Boundary> conflictContracts,
                      Set<Edge> relationships, String status, Refusal refusalReason) {}

    private static final int ACCESS = ACC_PUBLIC | ACC_PRIVATE | ACC_PROTECTED | ACC_STATIC | ACC_ABSTRACT;
    final Inputs inputs;
    final Program program;
    final Names names;
    final Map<String, Boundary> contracts = new TreeMap<>();
    final Map<String, ClassNode> replacements = new TreeMap<>();
    private final Map<String, Edit> edits = new HashMap<>();
    final Set<Edge> relationships = new LinkedHashSet<>();

    Contracts(Inputs inputs, Program program) {
        this.inputs = inputs;
        this.program = program;
        this.names = inputs.names;
    }

    /** Class-wide layouts also fix the declaration's own access. */
    ClassNode owner(String logical) {
        ClassNode type = type(logical);
        if ((type.access & ~ACC_SUPER) != ACC_PUBLIC) throw new Refused(Reason.ACCESS, logical);
        return replace(logical);
    }

    ClassNode replace(String logical) { return replacements.computeIfAbsent(claim(names.type(logical)), n -> inputs.definition(n).parse()); }

    private String claim(String name) {
        if (physical(name).methods.stream().anyMatch(m -> m.name.startsWith("axial$")))
            throw new Refused(Reason.OWNERSHIP_CONFLICT, name);
        return name;
    }

    /** Record the matched members as the contract that a loader must find unchanged. */
    Edit edit(Pass.Site site) {
        var edit = edits.computeIfAbsent(claim(site.owner()), n ->
            new Edit(program, program.code(n), inputs.definition(n).bytes()));
        replacements.put(site.owner(), edit.type);
        for (var point : site.points())
            record(point.owner(), point.method().name, point.method().desc, point.method().access);
        var symbols = new LinkedHashSet<>(site.symbols());
        if (site.template() != null) symbols.addAll(site.template().evidence());
        for (var symbol : symbols) {
            for (var m : physical(symbol.owner()).methods)
                if (m.name.equals(symbol.name()) && m.desc.equals(symbol.descriptor())) record(symbol.owner(), m.name, m.desc, m.access);
            for (var f : physical(symbol.owner()).fields)
                if (f.name.equals(symbol.name()) && f.desc.equals(symbol.descriptor())) record(symbol.owner(), f.name, f.desc, f.access);
        }
        return edit;
    }

    private void record(String owner, String name, String desc, int access) {
        contracts.get(owner).members.put(owner + "." + name + desc, new Member(name, desc, access));
    }

    ClassNode type(String logical) { return physical(names.type(logical)); }

    ClassNode physical(String name) {
        if (inputs.ambiguous(name)) throw new Refused(Reason.AMBIGUOUS_CLASS, name);
        var source = inputs.definition(name);
        if (source == null) throw new Refused(Reason.MISSING_CLASS, name);
        var type = inputs.node(name);
        if (type.version < 0 || type.version > inputs.java + 44) throw new Refused(Reason.JAVA_TARGET, name);
        contracts.computeIfAbsent(name, k -> new Boundary(source.archive(), source.sha256(), type.version,
            type.access, type.superName, List.copyOf(type.interfaces), new TreeMap<>()));
        return type;
    }

    void hierarchy(String owner, String parent, String... interfaces) {
        ClassNode type = type(owner);
        if (!Objects.equals(type.superName, names.type(parent))
            || !type.interfaces.equals(Arrays.stream(interfaces).map(names::type).toList()))
            throw new Refused(Reason.HIERARCHY, owner);
    }

    Member field(String owner, String name, int access, String... descriptors) {
        return resolve(owner, owner, name, access, false, descriptors);
    }

    boolean declares(String owner, String name, String descriptor) {
        var symbol = names.symbol(owner, name, descriptor);
        return type(owner).methods.stream().anyMatch(m ->
            m.name.equals(symbol.name()) && m.desc.equals(symbol.descriptor()));
    }

    Member method(String owner, String name, int access, String... descriptors) {
        return resolve(owner, owner, name, access, true, descriptors);
    }

    Member implementation(String owner, String declaration, String name, int access, String... descriptors) {
        method(declaration, name, ACC_PUBLIC | ACC_ABSTRACT, descriptors);
        return resolve(owner, declaration, name, access, true, descriptors);
    }

    private Member resolve(String owner, String declaration, String name, int access, boolean method, String[] descriptors) {
        var type = type(owner);
        String label = owner + "." + name;
        var matches = new ArrayList<Member>();
        boolean foundName = false;
        for (String desc : descriptors) {
            var key = names.symbol(declaration, name, desc);
            if (method) {
                for (var m : type.methods) if (m.name.equals(key.name())) {
                    foundName = true;
                    if (m.desc.equals(key.descriptor())) matches.add(new Member(m.name, m.desc, m.access));
                }
            } else {
                for (var f : type.fields) if (f.name.equals(key.name())) {
                    foundName = true;
                    if (f.desc.equals(key.descriptor())) matches.add(new Member(f.name, f.desc, f.access));
                }
            }
        }
        if (matches.isEmpty()) throw new Refused(foundName ? Reason.DESCRIPTOR : Reason.MISSING_MEMBER, label);
        if (matches.size() != 1) throw new Refused(Reason.AMBIGUOUS_MEMBER, label);
        Member member = matches.get(0);
        int mask = method ? ACCESS | ACC_NATIVE | ACC_SYNCHRONIZED : ACCESS | ACC_FINAL | ACC_VOLATILE;
        if ((member.access & mask) != access) throw new Refused(Reason.ACCESS, label);
        contracts.get(type.name).members.put(label + member.descriptor, member);
        return member;
    }

    MethodNode body(String owner, Member member) {
        return type(owner).methods.stream().filter(m -> m.name.equals(member.name) && m.desc.equals(member.descriptor))
            .findFirst().orElseThrow();
    }

    record Call(String owner, String name, String descriptor, int opcode) {
        String key() { return name + descriptor; }
    }

    static List<Call> calls(MethodNode method) {
        var result = new ArrayList<Call>();
        for (var instruction : method.instructions) {
            if (instruction instanceof MethodInsnNode call)
                result.add(new Call(call.owner, call.name, call.desc, call.getOpcode()));
            if (instruction instanceof InvokeDynamicInsnNode dynamic)
                for (Object arg : dynamic.bsmArgs)
                    if (arg instanceof Handle h)
                        result.add(new Call(h.getOwner(), h.getName(), h.getDesc(), INVOKEDYNAMIC));
        }
        return result;
    }

    void calls(String from, Member source, String to, Member target) {
        if (!callsDirectlyOrViaLambda(from, source, to, target))
            throw new Refused(Reason.BEHAVIOR, from + "." + source.name + " -> " + to + "." + target.name);
    }

    boolean callsDirectlyOrViaLambda(String from, Member source, String to, Member target) {
        return calls(type(from), body(from, source), names.type(to), target, true);
    }

    private boolean calls(ClassNode type, MethodNode method, String owner, Member target, boolean allowLambda) {
        for (var call : calls(method)) {
            boolean matches = call.owner.equals(owner) && call.key().equals(target.name + target.descriptor);
            if (allowLambda && call.opcode == INVOKEDYNAMIC && call.owner.equals(type.name)) {
                for (var helper : type.methods)
                    if ((helper.access & ACC_SYNTHETIC) != 0 && call.key().equals(helper.name + helper.desc)
                            && calls(type, helper, owner, target, false)) matches = true;
            }
            if (matches) {
                relationships.add(new Edge(type.name + "." + method.name + method.desc,
                    call.owner + "." + call.key(), call.opcode));
                return true;
            }
        }
        return false;
    }

    void reads(String from, Member source, String to, Member field) {
        fieldAccess(from, source, to, field, (field.access & ACC_STATIC) != 0 ? GETSTATIC : GETFIELD);
    }

    void writes(String owner, Member source, Member field) {
        fieldAccess(owner, source, owner, field, PUTFIELD);
    }

    private void fieldAccess(String from, Member source, String to, Member field, int opcode) {
        for (var instruction : body(from, source).instructions) {
            if (instruction instanceof FieldInsnNode ref && ref.getOpcode() == opcode &&
                ref.owner.equals(names.type(to)) && ref.name.equals(field.name) && ref.desc.equals(field.descriptor)) {
                relationships.add(new Edge(names.type(from) + "." + source.name + source.descriptor,
                    ref.owner + "." + ref.name + ref.desc, ref.getOpcode()));
                return;
            }
        }
        throw new Refused(Reason.BEHAVIOR, from + "." + source.name + " -> " + to + "." + field.name);
    }

    Capability result(String id, List<String> requires, String adapter, Refusal refusal) {
        var deps = new TreeSet<>(contracts.keySet());
        deps.removeAll(replacements.keySet());
        return new Capability(id, requires, adapter, new TreeSet<>(replacements.keySet()), deps, contracts, relationships,
            refusal == null ? "resolved" : "refused", refusal);
    }
}
