package axial;

import java.util.*;
import org.objectweb.asm.*;
import org.objectweb.asm.tree.*;

import static axial.Contracts.*;
import static axial.Pass.Cardinality.*;
import static org.objectweb.asm.Opcodes.*;

/** The narrator library identifies its only long-lived owner in every client. */
final class Speech {
    private static final String API = "com/mojang/text2speech/Narrator", VOICE = "L" + API + ";";
    private static final String OBJECT = "Ljava/lang/Object;";

    /** The first point stores the device. The rest are one irrelevant query and the reads that prove it. */
    static final Pass DEVICE = new Pass() {
        @Override public String id() { return "speech"; }
        @Override public Cardinality expects() { return ONE; }
        @Override public List<Site> match(Program p) { return devices(p); }
        @Override public void rewrite(Site site, Edit e) {
            var device = site.points().get(0);
            if (site.symbols().isEmpty()) e.replace(device, Edit.helper("Speech", "create", "()" + VOICE));
            else e.replace(device, e.handle(site.symbols().get(0)), e.get(site.symbols().get(1)),
                Edit.helper("Speech", "create", "(" + Edit.HANDLE + OBJECT + ")" + VOICE));
            e.movable(List.of(device));
            if (site.points().size() == 1) return;
            var query = site.points().get(1);
            for (var read : site.points().subList(2, site.points().size())) e.before(query, read.at().clone(null));
            e.replace(query, Edit.helper("Speech", "query", "(" + VOICE + OBJECT + OBJECT + ")Z"));
        }
    };

    /** The one method that repeats the availability query while a screen is open. */
    static final Pass SCREEN = new Pass() {
        @Override public String id() { return "screen_narration"; }
        @Override public Cardinality expects() { return ONE; }
        @Override public List<Site> match(Program p) { return queries(p); }
        @Override public void rewrite(Site site, Edit e) { e.wrap(site.points().get(0), "Speech", "automatic"); }
    };

    private static List<Pass.Site> devices(Program p) {
        var sites = new ArrayList<Pass.Site>();
        for (var create : p.facts().calls(API, "getNarrator", "()" + VOICE)) {
            // Screens that query a temporary device need the real answer.
            if (!(p.flow(create).use(create.at()) instanceof FieldInsnNode store) || store.getOpcode() != PUTFIELD
                    || !store.owner.equals(create.owner())) continue;
            supported(p);
            var points = new ArrayList<>(List.of(create));
            for (var query : p.facts().calls(API, "active", "()Z")) {
                var reads = query.owner().equals(create.owner()) ? irrelevant(p, query) : List.<AbstractInsnNode>of();
                if (reads.isEmpty()) continue;
                if (points.size() > 1) throw new Refused(Reason.AMBIGUOUS, create.owner());
                points.add(query);
                for (var read : reads) points.add(new Program.Point(query.owner(), query.method(), read));
            }
            sites.add(new Pass.Site(create.owner(), points, status(p, p.code(create.owner()))));
        }
        return sites;
    }

    // The helper must implement every abstract method of the installed interface.
    private static void supported(Program p) {
        for (var method : p.code(API).methods)
            if ((method.access & ACC_ABSTRACT) != 0 && !Set.of("say(Ljava/lang/String;)V", "say(Ljava/lang/String;Z)V",
                    "say(Ljava/lang/String;ZF)V", "active()Z", "clear()V", "destroy()V").contains(method.name + method.desc))
                throw new Refused(Reason.BEHAVIOR, API + "." + method.name);
    }

    /** The narrator's own setting and its OFF constant. Older clients store a plain number instead. */
    private static List<Names.Symbol> status(Program p, ClassNode owner) {
        var found = new ArrayList<List<Names.Symbol>>();
        for (var method : owner.methods) {
            if (!method.desc.startsWith("()L")) continue;
            var off = constant(p, Type.getReturnType(method.desc).getInternalName(), "OFF");
            if (off != null) found.add(List.of(new Names.Symbol(owner.name, method.name, method.desc), off));
        }
        if (found.size() > 1) throw new Refused(Reason.AMBIGUOUS, owner.name);
        return found.isEmpty() ? List.of() : found.get(0);
    }

    // Enum.valueOf needs the source name at run time, so it survives as a constructor argument.
    private static Names.Symbol constant(Program p, String type, String name) {
        if (!p.game(type) || !p.type(type).parent().equals("java/lang/Enum")) return null;
        for (var method : p.code(type).methods) {
            if (!method.name.equals("<clinit>")) continue;
            var flow = p.flow(type, method);
            for (var node : method.instructions) {
                if (!(node instanceof MethodInsnNode init) || !init.name.equals("<init>") || !init.owner.equals(type)
                        || !(flow.definition(init, 1) instanceof LdcInsnNode label) || !label.cst.equals(name)) continue;
                for (var use : flow.uses(flow.definition(init, 0)))
                    if (use instanceof FieldInsnNode field && field.getOpcode() == PUTSTATIC)
                        return new Names.Symbol(type, field.name, field.desc);
            }
        }
        return null;
    }

    // An availability query is irrelevant when its false branch leaves the region at
    // once and everything observable on its true branch still requires another setting.
    // The result reads the current setting and OFF again, in evaluation order.
    private static List<AbstractInsnNode> irrelevant(Program p, Program.Point query) {
        var flow = p.flow(query);
        if (!(flow.use(query.at()) instanceof JumpInsnNode branch)) return List.of();
        var region = flow.region(branch);
        if (region == null || flow.successor(branch, branch.getOpcode() == IFEQ) != region.exit()) return List.of();
        for (var node : region.body()) {
            if (!(node instanceof JumpInsnNode compare) || node.getOpcode() != IF_ACMPEQ && node.getOpcode() != IF_ACMPNE) continue;
            var reads = setting(p, flow, compare);
            boolean on = compare.getOpcode() == IF_ACMPNE;
            if (!reads.isEmpty() && flow.dominates(reads.get(reads.size() - 2), query.at())
                    && region.body().stream().filter(Speech::observable).allMatch(effect -> flow.guards(compare, on, effect)))
                return reads;
        }
        return List.of();
    }

    private static List<AbstractInsnNode> setting(Program p, Flow flow, JumpInsnNode compare) {
        for (int i = 0; i < 2; i++) {
            if (!(flow.definition(compare, i) instanceof FieldInsnNode off) || off.getOpcode() != GETSTATIC
                    || !new Names.Symbol(off.owner, off.name, off.desc).equals(constant(p, off.owner, "OFF"))) continue;
            var reads = new ArrayList<AbstractInsnNode>();
            for (var next = flow.definition(compare, 1 - i); next != null; next = flow.definition(next, 0)) {
                reads.add(0, next);
                if (next instanceof MethodInsnNode call && !accessor(p, call, 2)) return List.of();
                if (next.getOpcode() != GETFIELD) break;
            }
            if (reads.isEmpty() || reads.get(0).getOpcode() != INVOKESTATIC) continue;
            reads.add(off);
            return reads;
        }
        return List.of();
    }

    /** A static getter whose repetition cannot be observed. */
    private static boolean accessor(Program p, MethodInsnNode call, int depth) {
        if (depth == 0 || call.getOpcode() != INVOKESTATIC || !call.desc.startsWith("()") || !p.game(call.owner)) return false;
        for (var method : p.code(call.owner).methods)
            if (method.name.equals(call.name) && method.desc.equals(call.desc)) {
                for (var node : method.instructions)
                    if (observable(node) && !(node instanceof MethodInsnNode next && accessor(p, next, depth - 1))) return false;
                return true;
            }
        return false;
    }

    private static boolean observable(AbstractInsnNode node) {
        int op = node.getOpcode();
        return node instanceof MethodInsnNode || node instanceof InvokeDynamicInsnNode || op == PUTFIELD || op == PUTSTATIC
            || op >= IASTORE && op <= SASTORE || op == ATHROW || op == MONITORENTER || op == MONITOREXIT;
    }

    private static List<Pass.Site> queries(Program p) {
        var sites = new ArrayList<Pass.Site>();
        for (var device : devices(p)) {
            var available = p.facts().calls(API, "active", "()Z").stream()
                .filter(call -> call.owner().equals(device.owner()) && returned(p, call)).toList();
            if (available.size() != 1) continue;
            for (var call : p.facts().calls(device.owner(), available.get(0).method().name, "()Z"))
                if (!call.owner().equals(device.owner()) && decides(p.flow(call), call))
                    sites.add(new Pass.Site(call.owner(), List.of(call), List.of()));
        }
        return sites;
    }

    // A private predicate that observes nothing after the query only decides whether to narrate.
    private static boolean decides(Flow flow, Program.Point call) {
        if ((call.method().access & ACC_PRIVATE) == 0 || !call.method().desc.equals("()Z")) return false;
        for (var node : call.method().instructions)
            if (observable(node) && !flow.dominates(node, call.at())) return false;
        return true;
    }

    private static boolean returned(Program p, Program.Point call) {
        if (!call.method().desc.equals("()Z")) return false;
        int returns = 0;
        for (var node : call.method().instructions) if (node.getOpcode() == IRETURN) returns++;
        var use = p.flow(call).use(call.at());
        return returns == 1 && use != null && use.getOpcode() == IRETURN;
    }

    /** Keep only the overloads that the installed interface declares. */
    static byte[] bind(Program p, byte[] bytes) {
        var declared = new HashSet<String>();
        for (var method : p.code(API).methods) declared.add(method.name + method.desc);
        var writer = new ClassWriter(0);
        new ClassReader(bytes).accept(new ClassVisitor(ASM9, writer) {
            @Override public MethodVisitor visitMethod(int access, String name, String desc, String signature, String[] thrown) {
                boolean optional = name.equals("say") || name.equals("destroy");
                return optional && !declared.contains(name + desc) ? null : super.visitMethod(access, name, desc, signature, thrown);
            }
        }, 0);
        return writer.toByteArray();
    }
}
