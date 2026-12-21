package axial;

import java.util.*;
import org.objectweb.asm.tree.*;

import static axial.Facts.unique;
import static axial.Pass.Cardinality.ONE;
import static org.objectweb.asm.Opcodes.*;

/** Only a successful completion callback may arm the shorter first transition. */
final class Presentation {
    private static final String INITIAL = "axial$initial";

    /** Points: the exit timer's scale and the callback. Symbols: the reload queries and an optional fade flag. */
    static final Pass SPLASH = new Edges("splash_exit", ONE, Presentation::splash, (site, e) -> {
        var initial = e.field(INITIAL, "Z");
        e.replace(site.points().get(0), new VarInsnNode(ALOAD, 0), e.get(initial), Edit.helper("Presentation", "exit", "(Z)F"));
        var fade = site.symbols().size() < 3 ? List.of(new InsnNode(ICONST_0))
            : List.of(new VarInsnNode(ALOAD, 0), e.get(site.symbols().get(2)));
        var armed = new ArrayList<AbstractInsnNode>(List.of(new VarInsnNode(ALOAD, 0)));
        armed.addAll(fade);
        armed.add(Edit.helper("Presentation", "complete", "(Z)Z"));
        armed.add(e.put(initial));
        e.after(site.points().get(1), armed.toArray(AbstractInsnNode[]::new));
    });

    static final Pass TITLE = Edges.movable("initial_title", ONE, p -> {
        var scales = new ArrayList<Pass.Site>();
        for (String type : p.facts().literal("menu.singleplayer")) for (var scale : scales(p, type))
            if (p.flow(scale).definition(elapsed(p.flow(scale), scale.at()), 0).getOpcode() == LSUB)
                scales.add(new Pass.Site(type, List.of(scale), List.of()));
        return scales;
    }, (site, e) -> e.after(site.points().get(0), Edit.helper("Presentation", "title", "(F)F")));

    // The splash asks its reload whether it is done, rethrows a failure and then reports success.
    private static List<Pass.Site> splash(Program p) {
        String instance = Reload.find(p).instance();
        var check = unique(p.code(instance).methods, m -> m.desc.equals("()V"), "splash");
        var sites = new ArrayList<Pass.Site>();
        for (var call : p.facts().calls(instance, check.name, check.desc)) {
            // A loader can show the first splash through its own subclass, which never fades in.
            var replacements = p.facts().subclasses(call.owner());
            String owner = replacements.isEmpty() ? call.owner() : unique(replacements, n -> true, "splash");
            for (var method : p.code(owner).methods) for (var node : method.instructions)
                if (Facts.is(node, instance, check.name, check.desc))
                    transition(p, new Program.Point(owner, method, node)).ifPresent(sites::add);
        }
        return sites;
    }

    private static Optional<Pass.Site> transition(Program p, Program.Point check) {
        var call = (MethodInsnNode) check.at();
        var flow = p.flow(check);
        var ready = branch(flow, check, call.owner);
        var success = success(flow, check);
        var scales = scales(p, check.owner());
        var fades = p.code(check.owner()).fields.stream().filter(f -> f.desc.equals("Z")).toList();
        if (ready == null || success == null || scales.size() != 1 || fades.size() > 1) return Optional.empty();
        var symbols = new ArrayList<>(List.of(new Names.Symbol(call.owner, ready.name, ready.desc),
            new Names.Symbol(call.owner, call.name, call.desc)));
        for (var fade : fades) symbols.add(new Names.Symbol(check.owner(), fade.name, fade.desc));
        return Optional.of(new Pass.Site(check.owner(), List.of(scales.get(0),
            new Program.Point(check.owner(), check.method(), success)), symbols));
    }

    private static MethodInsnNode branch(Flow flow, Program.Point check, String instance) {
        for (var node : check.method().instructions)
            if (node instanceof MethodInsnNode query && query.owner.equals(instance) && query.desc.equals("()Z")
                    && flow.use(query) instanceof JumpInsnNode branch && branch.getOpcode() == IFEQ
                    && flow.dominates(flow.successor(branch, false), check.at())) return query;
        return null;
    }

    private static AbstractInsnNode success(Flow flow, Program.Point check) {
        for (var node : check.method().instructions) {
            if (!flow.dominates(check.at(), node)) continue;
            if (Facts.is(node, "java/lang/Runnable", "run", "()V")) return node;
            if (Facts.is(node, "java/util/function/Consumer", "accept", "(Ljava/lang/Object;)V")
                    && Facts.is(flow.definition(node, 1), "java/util/Optional", "empty", "()Ljava/util/Optional;")) return node;
        }
        return null;
    }

    /** Constants that turn elapsed milliseconds into the progress of a one or two second fade. */
    private static List<Program.Point> scales(Program p, String type) {
        var scales = new ArrayList<Program.Point>();
        for (var method : p.code(type).methods) for (var node : method.instructions)
            if (node instanceof LdcInsnNode scale && (scale.cst.equals(1000f) || scale.cst.equals(2000f))
                    && elapsed(p.flow(type, method), scale) != null) scales.add(new Program.Point(type, method, scale));
        return scales;
    }

    private static AbstractInsnNode elapsed(Flow flow, AbstractInsnNode scale) {
        var divide = flow.use(scale);
        if (divide == null || divide.getOpcode() != FDIV) return null;
        var time = flow.definition(divide, 0);
        return time != null && time.getOpcode() == L2F ? time : null;
    }
}
