package axial;

import java.util.*;
import org.objectweb.asm.tree.*;

/** Everything that one capability matched. A loader must find these members unchanged. */
final class Contracts {
    enum Reason { MISSING, AMBIGUOUS, UNVERIFIED, MISSING_CLASS, AMBIGUOUS_CLASS, MISSING_MEMBER, DESCRIPTOR, ACCESS,
                  BEHAVIOR, JAVA_TARGET, OWNERSHIP_CONFLICT, MISSING_PREREQUISITE, OUTPUT_CONFLICT }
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
    record Capability(String id, List<String> requires, String adapter, Set<String> ownedClasses,
                      Set<String> dependencyClasses, Map<String, Boundary> conflictContracts,
                      Map<String, Map<String, List<Edit.Span>>> movable, String status, Refusal refusalReason) {}

    final Program program;
    final Map<String, Boundary> boundaries = new TreeMap<>();
    final Map<String, Edit> edits = new TreeMap<>();
    /** What the edits of a class may assume, by the name of that class. */
    final Map<String, List<Pass.Proof>> proofs = new TreeMap<>();
    private final Inputs inputs;

    Contracts(Inputs inputs, Program program) {
        this.inputs = inputs;
        this.program = program;
    }

    /** Record the matched members and open their class for editing. */
    Edit edit(Pass.Site site) {
        var pristine = type(site.owner());
        if (pristine.methods.stream().anyMatch(m -> m.name.startsWith("axial$")))
            throw new Refused(Reason.OWNERSHIP_CONFLICT, site.owner());
        for (var point : site.points())
            record(point.owner(), new Member(point.method().name, point.method().desc, point.method().access));
        // A proof stands for all of its classes. Without it the edit keeps the original order, so none of them can refuse it.
        var symbols = new LinkedHashSet<>(site.proof() == null ? site.symbols() : List.of());
        if (site.proof() != null) proofs.computeIfAbsent(site.owner(), owner -> new ArrayList<>()).add(site.proof());
        if (site.template() != null) symbols.addAll(site.template().evidence());
        for (var symbol : symbols) {
            // Mods can change a class that the edit only names, and none can change the platform.
            if (symbol.name().isEmpty() || symbol.owner().startsWith("java/")) continue;
            var type = type(symbol.owner());
            for (var m : type.methods)
                if (m.name.equals(symbol.name()) && m.desc.equals(symbol.descriptor())) record(type.name, new Member(m.name, m.desc, m.access));
            for (var f : type.fields)
                if (f.name.equals(symbol.name()) && f.desc.equals(symbol.descriptor())) record(type.name, new Member(f.name, f.desc, f.access));
        }
        return edits.computeIfAbsent(site.owner(), name -> new Edit(program, pristine, inputs.definition(name).bytes()));
    }

    private void record(String owner, Member member) {
        boundaries.get(owner).members.put(owner + "." + member.name + member.descriptor, member);
    }

    private ClassNode type(String name) {
        if (inputs.ambiguous(name)) throw new Refused(Reason.AMBIGUOUS_CLASS, name);
        var type = program.code(name);
        if (type.version < 0 || type.version > inputs.java + 44) throw new Refused(Reason.JAVA_TARGET, name);
        var source = inputs.definition(name);
        boundaries.computeIfAbsent(name, k -> new Boundary(source.archive(), source.sha256(), type.version,
            type.access, type.superName, List.copyOf(type.interfaces), new TreeMap<>()));
        return type;
    }

    Capability result(String id, List<String> requires, String adapter, Refusal refusal) {
        var dependencies = new TreeSet<>(boundaries.keySet());
        dependencies.removeAll(edits.keySet());
        var movable = new TreeMap<String, Map<String, List<Edit.Span>>>();
        if (refusal == null) edits.forEach((owner, edit) -> movable.put(owner, edit.spans()));
        return new Capability(id, requires, adapter, new TreeSet<>(edits.keySet()), dependencies, boundaries, movable,
            refusal == null ? "resolved" : "refused", refusal);
    }
}
