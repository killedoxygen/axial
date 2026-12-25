package axial;

import java.util.*;
import java.util.stream.Stream;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/** Everything that one capability matched and changed. */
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

    record Capability(String id, List<String> requires, String adapter, Set<String> ownedClasses, Refusal refusalReason) {}

    final Program program;
    final Map<String, Edit> edits = new TreeMap<>();
    /** The members that a match rests on, by class. */
    private final Map<String, Set<String>> evidence = new TreeMap<>();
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
        for (var point : site.points()) rests(point.owner(), point.method().name + point.method().desc);
        var symbols = new LinkedHashSet<>(site.symbols());
        if (site.template() != null) symbols.addAll(site.template().evidence());
        for (var symbol : symbols) {
            // Mods can change a class that the edit only names, and none can change the platform.
            if (symbol.name().isEmpty() || symbol.owner().startsWith("java/")) continue;
            type(symbol.owner());
            rests(symbol.owner(), symbol.name() + symbol.descriptor());
        }
        return edits.computeIfAbsent(site.owner(), name -> new Edit(program, pristine, program.bytes(name)));
    }

    private void rests(String owner, String member) { evidence.computeIfAbsent(owner, name -> new TreeSet<>()).add(member); }

    private ClassNode type(String name) {
        if (inputs.ambiguous(name)) throw new Refused(Reason.AMBIGUOUS_CLASS, name);
        var type = program.code(name);
        if (type.version < 0 || type.version > inputs.java + 44) throw new Refused(Reason.JAVA_TARGET, name);
        return type;
    }

    /**
     * A mod can change what an edit takes the place of, what that calls in its class and what the match rests on. An
     * edit that keeps all other code of a method does not mind. It is the only kind for a loader that does not tell
     * what a class was like.
     */
    void undisturbed() {
        var needed = new TreeMap<String, Set<String>>();
        evidence.forEach((owner, members) -> needed.put(owner, new TreeSet<>(members)));
        edits.forEach((owner, edit) -> {
            var own = needed.computeIfAbsent(owner, name -> new TreeSet<>());
            own.removeAll(edit.kept());
            own.addAll(edit.replaced());
        });
        needed.forEach((owner, members) -> {
            byte[] original = inputs.original(owner);
            if (!Arrays.equals(original, program.bytes(owner))) undisturbed(original, program.code(owner), members, edits.get(owner));
        });
    }

    private static void undisturbed(byte[] original, ClassNode after, Set<String> members, Edit edit) {
        var before = new ClassNode();
        if (original != null) new ClassReader(original).accept(before, ClassReader.SKIP_FRAMES);
        var pending = new ArrayDeque<>(members);
        for (String member; (member = pending.poll()) != null;) {
            var was = method(before, member);
            var is = method(after, member);
            if (original == null || !(was == null || is == null ? was == is && fields(before, after, member, edit != null)
                    : Emitter.equal(was, is) && (edit != null || same(was.access, is.access)))) throw new Refused(Reason.OWNERSHIP_CONFLICT, after.name + "." + member);
            if (edit != null && was != null) for (String called : called(after.name, was, edit.method(member))) if (members.add(called)) pending.add(called);
        }
        if (edit == null) return;
        // An edit can take over every use of a member. A mod that uses it as well, or lets others do so, would then miss it.
        for (var member : edit.abandoned(original == null ? after : before)) {
            var was = access(before, member);
            if (was == null || visible(access(after, member)) > visible(was) || uses(before.methods, member) != uses(after.methods, member))
                throw new Refused(Reason.OWNERSHIP_CONFLICT, after.name + "." + member.name() + member.descriptor());
        }
    }

    /** Nobody else writes this field, or it is no member of this class at all. */
    private static boolean fields(ClassNode before, ClassNode after, String member, boolean own) {
        var was = field(before, member);
        var is = field(after, member);
        return was == null || is == null ? was == is : (own || same(was.access, is.access)) && writes(before, was) == writes(after, was);
    }

    private static FieldNode field(ClassNode type, String member) {
        return type.fields.stream().filter(field -> (field.name + field.desc).equals(member)).findFirst().orElse(null);
    }

    /** Wider access changes nothing for a member that is public already. */
    private static boolean same(int before, int after) {
        return visible(before) == visible(after) && (before & (ACC_STATIC | ACC_FINAL)) == (after & (ACC_STATIC | ACC_FINAL)) || (before & after & ACC_PUBLIC) != 0;
    }

    private static int visible(int access) {
        return (access & ACC_PUBLIC) != 0 ? 3 : (access & ACC_PROTECTED) != 0 ? 2 : (access & ACC_PRIVATE) != 0 ? 0 : 1;
    }

    private static MethodNode method(ClassNode type, String member) {
        return type.methods.stream().filter(method -> (method.name + method.desc).equals(member)).findFirst().orElse(null);
    }

    private static Integer access(ClassNode type, Symbol member) {
        String key = member.name() + member.descriptor();
        var method = method(type, key);
        var field = field(type, key);
        return method != null ? (Integer) method.access : field != null ? (Integer) field.access : null;
    }

    private static long writes(ClassNode type, FieldNode field) {
        return type.methods.stream().flatMap(method -> Stream.of(method.instructions.toArray())).filter(node -> node instanceof FieldInsnNode use
            && (use.getOpcode() == PUTFIELD || use.getOpcode() == PUTSTATIC) && use.owner.equals(type.name) && use.name.equals(field.name) && use.desc.equals(field.desc)).count();
    }

    /** How often these methods read a field or call a method. */
    static long uses(Collection<MethodNode> methods, Symbol member) {
        return methods.stream().flatMap(method -> Stream.of(method.instructions.toArray())).filter(node ->
            node instanceof FieldInsnNode use && (use.getOpcode() == GETFIELD || use.getOpcode() == GETSTATIC) && member.equals(new Symbol(use.owner, use.name, use.desc))
                || node instanceof MethodInsnNode call && member.equals(Symbol.of(call))).count();
    }

    /** The methods of a class that these name. */
    private static Set<String> called(String owner, MethodNode... methods) {
        var found = new HashSet<String>();
        for (var method : methods) if (method != null) for (var node : method.instructions) {
            if (node instanceof MethodInsnNode call && call.owner.equals(owner)) found.add(call.name + call.desc);
            var constants = node instanceof LdcInsnNode constant ? new Object[]{constant.cst} : node instanceof InvokeDynamicInsnNode site ? site.bsmArgs : new Object[0];
            for (Object constant : constants) if (constant instanceof Handle body && body.getOwner().equals(owner) && body.getDesc().startsWith("(")) found.add(body.getName() + body.getDesc());
        }
        return found;
    }

    /** What an edit adds to a class can be for another one of the same capability. */
    void joined() {
        for (var edit : edits.values()) for (var method : edit.type.methods) for (var node : method.instructions) {
            var use = node instanceof FieldInsnNode field ? new Symbol(field.owner, field.name, field.desc) : node instanceof MethodInsnNode call ? Symbol.of(call) : null;
            if (use != null && use.name().startsWith("axial$") && (edits.get(use.owner()) == null || access(edits.get(use.owner()).type, use) == null))
                throw new Refused(Reason.MISSING_MEMBER, use.owner() + "." + use.name());
        }
    }

    Capability result(String id, List<String> requires, String adapter, Refusal refusal) {
        return new Capability(id, requires, adapter, new TreeSet<>(edits.keySet()), refusal);
    }
}
